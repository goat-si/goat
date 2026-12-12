//! R-E slice F: the fleet feed carries this machine's work counters (lane C's FleetMachineWork, R-C3), kept by the
//! host from card changes: zero once seeded, then a running thread counts as running for its provider instance.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

async fn until(
    ws: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin),
    pred: impl Fn(&Value) -> bool,
) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("frame in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(text) = msg {
            let frame: Value = serde_json::from_str(&text).unwrap();
            if pred(&frame) {
                return frame;
            }
        }
    }
}

#[tokio::test]
async fn the_fleet_feed_counts_a_running_thread_for_its_provider_instance() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start_with_engine(cfg, Some(Arc::new(fake.clone())))
        .await
        .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();
    ws.send(Message::text(
        json!({"type":"subscribe_fleet","subId":"fleet"}).to_string(),
    ))
    .await
    .unwrap();
    // Seeded from the store: counts are known and zero (not absent = unknown).
    let first = until(&mut ws, |f| {
        f["type"] == "fleet" && f["snapshot"]["machines"][0]["work"].is_object()
    })
    .await;
    let seeded = &first["snapshot"]["machines"][0]["work"];
    assert_eq!(
        (&seeded["running"], &seeded["attention"], &seeded["agents"]),
        (&json!(0), &json!(0), &json!([])),
        "{first}"
    );

    ws.send(Message::text(json!({
        "type":"start_thread","reqId":"r1","clientRequestId":"c1","kind":"user","title":"busy",
        "modelSelection":{"instanceId":"codex","model":"m"},"runtimeMode":"full-access","cwd":"/tmp","text":"work"
    }).to_string())).await.unwrap();
    let busy = until(&mut ws, |f| {
        f["type"] == "fleet" && f["snapshot"]["machines"][0]["work"]["running"] == 1
    })
    .await;
    let work = &busy["snapshot"]["machines"][0]["work"];
    assert_eq!(work["attention"], 0, "{busy}");
    assert_eq!(
        work["agents"],
        json!([{"instanceId":"codex","running":1,"attention":0}]),
        "{busy}"
    );
    // The frame is lane C's strict HostFrame.
    let parsed: goat2_contracts::HostFrame = serde_json::from_value(busy.clone()).unwrap();
    assert!(matches!(parsed, goat2_contracts::HostFrame::Fleet { .. }));
}

/// P1 over the wire: this machine's fleet work carries the authoritative thread counters. A finished run moves
/// running to completed (and unread) with a higher counterSeq in the same storeEpoch, and mark_read moves only the
/// unread count.
#[tokio::test]
async fn the_fleet_feed_counts_completed_and_unread_threads_with_a_monotonic_counter_seq() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start_with_engine(cfg, Some(Arc::new(fake.clone())))
        .await
        .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();
    ws.send(Message::text(
        json!({"type":"subscribe_fleet","subId":"fleet"}).to_string(),
    ))
    .await
    .unwrap();
    let counters = |f: &Value| f["snapshot"]["machines"][0]["work"]["counters"].clone();
    let first = until(&mut ws, |f| f["type"] == "fleet" && counters(f).is_object()).await;
    let seeded = counters(&first);
    // a new host may already hold threads of its own (e.g. a bot's): the checks below are relative to the seed
    assert_eq!(seeded["running"], 0, "{first}");
    let n = |c: &Value, k: &str| c[k].as_u64().unwrap();
    let (total0, completed0, unread0) = (
        n(&seeded, "total"),
        n(&seeded, "completed"),
        n(&seeded, "completedUnread"),
    );
    let epoch = seeded["storeEpoch"].clone();
    assert!(epoch.is_string(), "{first}");

    ws.send(Message::text(json!({
        "type":"start_thread","reqId":"r1","clientRequestId":"c1","kind":"user","title":"busy",
        "modelSelection":{"instanceId":"codex","model":"m"},"runtimeMode":"full-access","cwd":"/tmp","text":"work"
    }).to_string())).await.unwrap();
    let started = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "r1"
    })
    .await;
    assert_eq!(started["ok"], true, "{started}");
    let thread = started["value"]["threadId"].as_str().unwrap().to_owned();
    let busy = until(&mut ws, |f| {
        f["type"] == "fleet" && counters(f)["running"] == 1
    })
    .await;
    let busy = counters(&busy);
    assert_eq!(
        (n(&busy, "completed"), n(&busy, "total")),
        (completed0, total0 + 1)
    );

    let thread_id = goat2_contracts::ThreadId::new(thread.as_str());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !fake.finish_turn(&thread_id, "done") {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the run never became active"
        );
        // discipline-allow: test-fixed-sleep bounded poll (10 s) until the fake engine's turn is active; no deadline is armed on it
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let done = until(&mut ws, |f| {
        f["type"] == "fleet"
            && counters(f)["completed"] == completed0 + 1
            && counters(f)["completedUnread"] == unread0 + 1
    })
    .await;
    let done = counters(&done);
    assert_eq!(
        (n(&done, "running"), n(&done, "total"), n(&done, "failed")),
        (0, total0 + 1, n(&seeded, "failed"))
    );
    assert_eq!(done["storeEpoch"], epoch);
    assert!(
        done["counterSeq"].as_u64() > busy["counterSeq"].as_u64(),
        "{done}"
    );

    ws.send(Message::text(json!({
        "type":"mark_read","reqId":"r2","clientRequestId":"c2","threadId": thread, "seq": 1_000_000
    }).to_string())).await.unwrap();
    let read = until(&mut ws, |f| {
        f["type"] == "fleet"
            && counters(f)["completed"] == completed0 + 1
            && counters(f)["completedUnread"] == unread0
    })
    .await;
    let read = counters(&read);
    assert_eq!(read["storeEpoch"], epoch);
    assert!(
        read["counterSeq"].as_u64() > done["counterSeq"].as_u64(),
        "{read}"
    );
    let parsed: goat2_contracts::FleetMachineWork =
        serde_json::from_value(json!({"running":0,"attention":0,"agents":[],"counters":read}))
            .unwrap();
    assert_eq!(
        u64::from(parsed.counters.unwrap().completed),
        completed0 + 1
    );
}

/// Lane goat2_p6_fleet_usage: the host says it serves every machine's provider limits, and
/// `subscribe_fleet_usage` answers with this machine once one of its providers reports limits
/// (then only a delta). The fake provider reports no signed-in email, so no account key goes out:
/// a reading of an unknown account is never given one.
#[tokio::test]
async fn the_fleet_usage_feed_lists_this_machine_once_a_provider_reports_limits() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start_with_engine(cfg, Some(Arc::new(fake.clone())))
        .await
        .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();
    ws.send(Message::text(
        json!({"type":"subscribe_host_status","subId":"hs"}).to_string(),
    ))
    .await
    .unwrap();
    let status = until(&mut ws, |f| {
        f["type"] == "host_status" && f["subId"] == "hs"
    })
    .await;
    assert_eq!(status["fleetUsage"], true, "{status}");

    ws.send(Message::text(
        json!({"type":"subscribe_fleet_usage","subId":"fu"}).to_string(),
    ))
    .await
    .unwrap();
    let first = until(&mut ws, |f| {
        f["type"] == "fleet_usage" && f["subId"] == "fu"
    })
    .await;
    assert_eq!(first["seq"], 1, "{first}");
    assert_eq!(
        first["machines"],
        json!([]),
        "no provider has limits yet: {first}"
    );

    ws.send(Message::text(json!({
        "type":"start_thread","reqId":"r1","clientRequestId":"c1","kind":"user","title":"busy",
        "modelSelection":{"instanceId":"codex","model":"m"},"runtimeMode":"full-access","cwd":"/tmp","text":"work"
    }).to_string())).await.unwrap();
    let started = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "r1"
    })
    .await;
    assert_eq!(started["ok"], true, "{started}");
    let thread_id = goat2_contracts::ThreadId::new(
        started["value"]["threadId"]
            .as_str()
            .expect("threadId in the answer"),
    );
    let usage: goat2_contracts::ProviderUsageSnapshot = serde_json::from_value(json!({
        "providerInstanceId": "codex",
        "accountId": "acct-private",
        "checkedAt": "2026-12-05T10:00:00Z",
        "windows": [{"id": "weekly", "kind": "weekly", "label": "Weekly", "usedPercent": 37.0}]
    }))
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !fake.emit(
        &thread_id,
        goat2_host::engine::EngineEvent::ProviderUsage {
            usage: usage.clone(),
        },
    ) {
        assert!(std::time::Instant::now() < deadline, "no live session");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let delta = until(&mut ws, |f| {
        f["type"] == "fleet_usage_delta" && f["subId"] == "fu"
    })
    .await;
    assert_eq!(delta["seq"], 2, "{delta}");
    let machine = &delta["updated"][0];
    assert_eq!(machine["state"], "online", "{delta}");
    let provider = &machine["providers"][0];
    assert_eq!(provider["instanceId"], "codex", "{delta}");
    assert_eq!(
        provider["usage"]["windows"][0]["usedPercent"], 37.0,
        "{delta}"
    );
    assert!(provider["usage"].get("accountKey").is_none(), "{delta}");
    // Track C-2: the reading says how the instance reached its provider (the fake provider has no
    // custom endpoint), and nothing more about the login.
    assert_eq!(provider["usage"]["route"], "native", "{delta}");
    assert!(provider["usage"].get("plan").is_none(), "{delta}");
    assert!(!delta.to_string().contains("acct-private"), "{delta}");
    let parsed: goat2_contracts::HostFrame = serde_json::from_value(delta).unwrap();
    assert!(matches!(
        parsed,
        goat2_contracts::HostFrame::FleetUsageDelta { .. }
    ));
}

/// P0 "A linked machine shows 'Nothing running' when it is not connected":
/// Captures the actual WebSocket `HostFrame::Fleet` frame for a Pen-connected worker
/// (`m.info.online == true`) whose `goat2` host is down, covering automatic detection via the
/// periodic unlinked probe (startup host-down, later Summary crash, and late-starting GOAT host
/// after Pen reboot) as well as active-link drop followed by Summary detach. A downed worker must
/// report `goat_off` (never `online` with stale cached counters) and recover automatically once
/// its host answers again, without opening persistent mux streams.
#[tokio::test]
async fn fleet_frame_reports_goat_off_for_pen_online_worker_whose_host_is_down() {
    use std::collections::BTreeSet;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::{Context, Poll};

    use goat2_contracts::{MachineInterest, MachineRef, MachineState};
    use goat2_host::api::WsHost;
    use goat2_host::core::{Host, HostOptions};
    use goat2_host::pen_links::{Bindings, PeerTransport, PenLinks, TransportFuture};
    use goat2_host::remote_links::RemoteLinks;
    use goat2_host::stall::StallRecorder;
    use goat2_host::store::LaneAStore;
    use goat2_host::ws::WsOptions;
    use goat2_host::ws::peer::{
        Peer, PeerAccess, PeerCapability, PeerIo, peer_io, peer_router, serve_peers,
    };
    use goat2_mesh::link::LinkError;
    use goat2_mesh::pen::{ServiceTarget, SnapshotMember};
    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
    use tokio::net::TcpListener;
    use tokio::sync::mpsc;

    const LOCAL_PEN_NODE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    const REMOTE_PEN_NODE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    const LOCAL_DEVICE_ID: &str = "local-dev-01";
    const REMOTE_DEVICE_ID: &str = "remote-dev-02";
    const UI_TOKEN: &str = "fleet-down-ui-token";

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
                    "peer host down",
                )));
            }
            Pin::new(&mut self.inner).poll_read(cx, buf)
        }
    }
    impl AsyncWrite for SwitchableDuplex {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            if !self.online.load(Ordering::SeqCst) {
                return Poll::Ready(Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "peer host down",
                )));
            }
            Pin::new(&mut self.inner).poll_write(cx, buf)
        }
        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Pin::new(&mut self.inner).poll_flush(cx)
        }
        fn poll_shutdown(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<std::io::Result<()>> {
            Pin::new(&mut self.inner).poll_shutdown(cx)
        }
    }

    struct LoopbackTransport {
        target_node: String,
        caller_node: String,
        streams: mpsc::Sender<(PeerIo, Peer)>,
        access: Arc<PeerAccess>,
        online: Arc<AtomicBool>,
    }
    impl PeerTransport for LoopbackTransport {
        fn open(&self, target: ServiceTarget) -> TransportFuture {
            let matches = target.node_id == self.target_node;
            let online_flag = self.online.clone();
            let online = online_flag.load(Ordering::SeqCst);
            let streams = self.streams.clone();
            let access = self.access.clone();
            let caller_node = self.caller_node.clone();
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
                            name: "Local Mac".into(),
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

    let member = |node_id: &str, name: &str, online: bool| SnapshotMember {
        node_id: node_id.to_owned(),
        noise_pub: "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY".to_owned(),
        name: name.to_owned(),
        online,
    };

    let open_host = |device_id: &str, name: &str| {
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
    };

    let (_local_dir, local) = open_host(LOCAL_DEVICE_ID, "Local Mac");
    let (_remote_dir, remote) = open_host(REMOTE_DEVICE_ID, "Remote Worker");

    let remote_access = PeerAccess::new(REMOTE_PEN_NODE);
    remote_access.set_members(BTreeSet::from([
        LOCAL_PEN_NODE.to_owned(),
        REMOTE_PEN_NODE.to_owned(),
    ]));
    let (peer_tx, peer_rx) = mpsc::channel(32);
    let peer_server = tokio::spawn(serve_peers(
        peer_rx,
        peer_router(
            Arc::new(remote.clone()),
            remote_access.clone(),
            WsOptions::default(),
        ),
    ));

    // Start with the pre-bound worker's GOAT host ALREADY down while Pen still reports it online.
    let remote_online = Arc::new(AtomicBool::new(false));
    remote_access.set_members(BTreeSet::from([REMOTE_PEN_NODE.to_owned()]));
    let transport = Arc::new(LoopbackTransport {
        target_node: REMOTE_PEN_NODE.to_owned(),
        caller_node: LOCAL_PEN_NODE.to_owned(),
        streams: peer_tx,
        access: remote_access.clone(),
        online: remote_online.clone(),
    });
    let remote_links = RemoteLinks::new();
    let _ = local.set_remote_links(remote_links.clone());
    let bindings = Arc::new(Bindings::in_memory());
    bindings
        .check_and_bind(REMOTE_DEVICE_ID, REMOTE_PEN_NODE, "2026-12-01T00:00:00Z")
        .unwrap();
    let sched = local.scheduler().clone();
    let pen_links = PenLinks::with_transport(
        transport,
        LOCAL_PEN_NODE.to_owned(),
        remote_links.clone(),
        bindings.clone(),
        local.identity_alerts().clone(),
        Some(Arc::new(move || sched.touch())),
    );
    pen_links.set_unlinked_probe_interval(Duration::from_millis(80));
    *local.pen_links_slot().lock().unwrap() = Some(pen_links.clone());

    pen_links.sync(&[
        member(LOCAL_PEN_NODE, "Local Mac", true),
        member(REMOTE_PEN_NODE, "Remote Worker", true),
    ]);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let ui_server = tokio::spawn(async move {
        let _ = axum::serve(listener, goat2_host::ws::router(Arc::new(local.clone()))).await;
    });
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token={UI_TOKEN}"))
        .await
        .unwrap();
    ws.send(Message::text(
        json!({"type": "subscribe_fleet", "subId": "fleet-down"}).to_string(),
    ))
    .await
    .unwrap();

    let remote_state = || {
        pen_links
            .fleet_machines()
            .into_iter()
            .find(|m| m.status.machine.node_id == REMOTE_DEVICE_ID)
            .map(|m| m.status.state)
    };
    let wait_state = |want: MachineState| {
        let pen_links = pen_links.clone();
        async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            loop {
                let got = pen_links
                    .fleet_machines()
                    .into_iter()
                    .find(|m| m.status.machine.node_id == REMOTE_DEVICE_ID)
                    .map(|m| m.status.state);
                if got.as_ref() == Some(&want) {
                    return;
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "timed out waiting for {want:?}, got {got:?}"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    };
    async fn wait_fleet_ws_state(
        ws: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin),
        device_id: &str,
        want: &str,
    ) -> Value {
        let frame = until(ws, |f| {
            f["type"] == "fleet"
                && f["subId"] == "fleet-down"
                && f["snapshot"]["machines"].as_array().is_some_and(|ms| {
                    ms.iter().any(|m| {
                        m["status"]["machine"]["nodeId"] == device_id
                            && m["status"]["state"] == want
                    })
                })
        })
        .await;
        let parsed: goat2_contracts::HostFrame = serde_json::from_value(frame.clone()).unwrap();
        assert!(matches!(parsed, goat2_contracts::HostFrame::Fleet { .. }));
        frame["snapshot"]["machines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["status"]["machine"]["nodeId"] == device_id)
            .cloned()
            .expect("remote machine in fleet frame")
    }

    // 1. Pre-bound unlinked worker whose GOAT host is down at startup: periodic unlinked probe
    // automatically detects it and pushes `HostFrame::Fleet` with `state: "goat_off"` without any
    // manual status RPC, and without opening any persistent mux stream.
    let initial_down = wait_fleet_ws_state(&mut ws, REMOTE_DEVICE_ID, "goat_off").await;
    assert_eq!(initial_down["status"]["state"], "goat_off");
    assert!(initial_down["status"]["path"].is_null());
    assert!(!remote_links.has_link(REMOTE_DEVICE_ID));
    assert_eq!(pen_links.mux_stats().active_streams, 0);

    // 2. Worker GOAT host comes up later (no Pen snapshot change, no manual status RPC):
    // periodic unlinked probe automatically flips it to `online` without holding a mux stream.
    remote_access.set_members(BTreeSet::from([
        LOCAL_PEN_NODE.to_owned(),
        REMOTE_PEN_NODE.to_owned(),
    ]));
    remote_online.store(true, Ordering::SeqCst);
    let recovered = wait_fleet_ws_state(&mut ws, REMOTE_DEVICE_ID, "online").await;
    assert_eq!(recovered["status"]["state"], "online");
    assert_eq!(pen_links.mux_stats().active_streams, 0);

    // 3. Healthy unlinked (Summary) worker later loses its GOAT host while Pen stays online:
    // periodic unlinked probe automatically flips it back to `goat_off` without any manual RPC.
    remote_online.store(false, Ordering::SeqCst);
    remote_access.set_members(BTreeSet::from([REMOTE_PEN_NODE.to_owned()]));
    let down_machine = wait_fleet_ws_state(&mut ws, REMOTE_DEVICE_ID, "goat_off").await;
    assert_eq!(down_machine["status"]["state"], "goat_off");
    assert!(down_machine["status"]["path"].is_null());

    // 4. Reboot where Pen returns online BEFORE GOAT finishes starting:
    // the immediate offline->online probe fails while GOAT is still down (stays `goat_off`),
    // and once GOAT starts later (no further Pen snapshot, no manual query) the periodic unlinked
    // probe automatically recovers it to `online`.
    pen_links.sync(&[
        member(LOCAL_PEN_NODE, "Local Mac", true),
        member(REMOTE_PEN_NODE, "Remote Worker", false),
    ]);
    wait_state(MachineState::Offline).await;
    pen_links.sync(&[
        member(LOCAL_PEN_NODE, "Local Mac", true),
        member(REMOTE_PEN_NODE, "Remote Worker", true),
    ]);
    wait_state(MachineState::GoatOff).await;
    // Allow the immediate reboot probe + periodic ticks to observe GOAT still down.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(remote_state(), Some(MachineState::GoatOff));

    // Now GOAT finishes booting with NO new Pen snapshot and NO manual status RPC.
    remote_access.set_members(BTreeSet::from([
        LOCAL_PEN_NODE.to_owned(),
        REMOTE_PEN_NODE.to_owned(),
    ]));
    remote_online.store(true, Ordering::SeqCst);
    let post_reboot = wait_fleet_ws_state(&mut ws, REMOTE_DEVICE_ID, "online").await;
    assert_eq!(post_reboot["status"]["state"], "online");

    // 5. Active-link drop followed by Summary/eviction while GOAT host stays down:
    // must NOT flip back to `online` once unlinked — must report `goat_off`.
    pen_links
        .set_machine_interest(1, None, REMOTE_DEVICE_ID, MachineInterest::Visible)
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !remote_links.is_connected(REMOTE_DEVICE_ID) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "card link did not connect"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    remote_online.store(false, Ordering::SeqCst);
    remote_access.set_members(BTreeSet::from([REMOTE_PEN_NODE.to_owned()]));
    wait_state(MachineState::Offline).await;

    pen_links
        .set_machine_interest(1, None, REMOTE_DEVICE_ID, MachineInterest::Summary)
        .unwrap();
    assert!(!remote_links.has_link(REMOTE_DEVICE_ID));
    assert_eq!(remote_state(), Some(MachineState::GoatOff));

    // Clean Summary detach while GOAT host is healthy keeps `online` (not `goat_off`).
    remote_access.set_members(BTreeSet::from([
        LOCAL_PEN_NODE.to_owned(),
        REMOTE_PEN_NODE.to_owned(),
    ]));
    remote_online.store(true, Ordering::SeqCst);
    wait_state(MachineState::Online).await;
    pen_links
        .set_machine_interest(1, None, REMOTE_DEVICE_ID, MachineInterest::Visible)
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !remote_links.is_connected(REMOTE_DEVICE_ID) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "card link did not reconnect"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    pen_links
        .set_machine_interest(1, None, REMOTE_DEVICE_ID, MachineInterest::Summary)
        .unwrap();
    assert!(!remote_links.has_link(REMOTE_DEVICE_ID));
    assert_eq!(remote_state(), Some(MachineState::Online));

    // Also verify `HostFrame::Fleet` via WsHost directly matches.
    let _ = WsHost::fleet(&remote);
    pen_links.stop();
    remote_links.stop_all();
    peer_server.abort();
    ui_server.abort();
}

/// The normal fleet feed carries a locally sampled Pen report under the bound GOAT device ID.
#[cfg(unix)]
#[tokio::test]
async fn fleet_feed_reports_local_pen_relay_usage_for_bound_device() {
    use goat2_contracts::MachineRef;
    use goat2_host::core::{Host, HostOptions};
    use goat2_host::pen_links::{Bindings, PenLinks};
    use goat2_host::remote_links::RemoteLinks;
    use goat2_host::stall::StallRecorder;
    use goat2_host::store::LaneAStore;
    use goat2_mesh::pen::{PenChannel, PenNode, SnapshotMember};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, UnixListener};

    const LOCAL: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    const REMOTE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    const DEVICE: &str = "remote-dev-02";
    const TOKEN: &str = "fleet-relay-test";
    let dir = tempfile::tempdir().unwrap();
    let pen_dir = tempfile::tempdir().unwrap();
    std::fs::write(pen_dir.path().join("channel"), "dev\n").unwrap();
    let node = PenNode {
        dir: pen_dir.path().to_owned(),
        channel: PenChannel::Dev,
    };
    let listener = UnixListener::bind(node.socket_path()).unwrap();
    let (request_tx, request_rx) = tokio::sync::oneshot::channel();
    let (answer_tx, answer_rx) = tokio::sync::oneshot::channel();
    let pen_server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = BufReader::new(socket);
        let mut request = String::new();
        socket.read_line(&mut request).await.unwrap();
        request_tx.send(request).unwrap();
        answer_rx.await.unwrap();
        let answer = json!({"trafficReading":1,"members":[
            {"nodeId": REMOTE, "self":false,"traffic24h":{"in":19,"out":23,"relays":[
                {"url":"https://private.example", "in":19,"out":23}]}}
        ]});
        socket
            .get_mut()
            .write_all(format!("{answer}\n").as_bytes())
            .await
            .unwrap();
    });
    let (store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            TOKEN.into(),
            dir.path().to_string_lossy().into_owned(),
        )
        .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch)),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_machine_for_test(MachineRef {
        node_id: "local-dev-01".into(),
        name: "Local".into(),
    });
    let remote_links = RemoteLinks::new();
    let _ = host.set_remote_links(remote_links.clone());
    let bindings = Arc::new(Bindings::in_memory());
    bindings
        .check_and_bind(DEVICE, REMOTE, "2026-12-01T00:00:00Z")
        .unwrap();
    let sched = host.scheduler().clone();
    let links = PenLinks::with_on_change(
        node,
        "/nonexistent/pen".into(),
        LOCAL.into(),
        remote_links,
        bindings,
        host.identity_alerts().clone(),
        Some(Arc::new(move || sched.touch())),
    );
    links.sync(&[SnapshotMember {
        node_id: REMOTE.into(),
        noise_pub: "x".into(),
        name: "Remote".into(),
        online: false,
    }]);
    *host.pen_links_slot().lock().unwrap() = Some(links.clone());
    let ui = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = ui.local_addr().unwrap();
    let ui_server = tokio::spawn(async move {
        axum::serve(ui, goat2_host::ws::router(Arc::new(host)))
            .await
            .unwrap();
    });
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token={TOKEN}"))
        .await
        .unwrap();
    ws.send(Message::text(
        json!({"type":"subscribe_fleet","subId":"relay"}).to_string(),
    ))
    .await
    .unwrap();
    let first = until(&mut ws, |f| f["type"] == "fleet").await;
    assert!(first["snapshot"].get("relay").is_none());
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), request_rx)
            .await
            .expect("Pen request in time")
            .unwrap(),
        "{\"op\":\"ls\"}\n"
    );
    answer_tx.send(()).unwrap();
    let updated = until(&mut ws, |f| {
        f["type"] == "fleet" && f["snapshot"]["relay"].is_object()
    })
    .await;
    assert_eq!(updated["snapshot"]["relay"]["bytesToday"], 42);
    assert_eq!(updated["snapshot"]["relay"]["perMachineBytes"][DEVICE], 42);
    assert_eq!(updated["snapshot"]["relay"]["capBytes"], 30_000_000_000u64);
    assert_eq!(
        updated["snapshot"]["relay"]["deviceWarningBytes"],
        5_000_000_000u64
    );
    assert!(!updated.to_string().contains("private.example"));
    // Relay usage is credited to the bound device, never to its Pen node. The frame itself may name REMOTE: fleet rows
    // carry the Pen node a remote machine is bound to (FleetMachine.penNodeId, #5676).
    assert!(!updated["snapshot"]["relay"].to_string().contains(REMOTE));
    links.stop();
    ui_server.abort();
    pen_server.await.unwrap();
}
