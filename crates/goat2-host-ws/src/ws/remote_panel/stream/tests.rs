use std::sync::atomic::{AtomicUsize, Ordering};

use goat2_contracts::{LiveViewInputEvent, PreviewFrameSurface, ThreadId};
use goat2_host_peer::rpc::{OpenedPeerStream, RemoteDialError};
use tokio::sync::{Notify, broadcast, mpsc};

use super::*;
use crate::api::{BotProfile, CardUpdate, Command, CommandReply, StreamingItem, ThreadLive};

struct StallingDialer {
    gate: Arc<Notify>,
}

#[async_trait::async_trait]
impl PeerDialer for StallingDialer {
    async fn open_rpc_stream(&self, _host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        self.gate.notified().await;
        Err(RemoteDialError::Unreachable("offline".into()))
    }
}

struct RemotePanelTestHost {
    dialer: Arc<dyn PeerDialer>,
    rpc_calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl WsHost for RemotePanelTestHost {
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }

    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }

    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
    }

    fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        tokio::sync::watch::channel(Vec::new()).1
    }

    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        Ok(tokio::sync::watch::channel(Vec::new()).1)
    }

    fn ui_token(&self) -> String {
        "tok".into()
    }
    fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
        unimplemented!("not used in stream queue tests")
    }
    fn bots(&self) -> Vec<BotProfile> {
        Vec::new()
    }
    fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
        broadcast::channel(1).1
    }
    fn watch_thread(
        &self,
        _thread_id: &ThreadId,
    ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
        (broadcast::channel(1).1, Vec::new())
    }
    fn live_streams(&self, _thread_id: &ThreadId, _streams: &[u64]) -> HashSet<u64> {
        HashSet::new()
    }
    fn running_items(&self, _thread_id: &ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>> {
        Vec::new()
    }
    fn item_is_running(
        &self,
        _thread_id: &ThreadId,
        _item: &Arc<goat2_contracts::TurnItem>,
    ) -> bool {
        false
    }
    async fn command(&self, _command: Command) -> CommandReply {
        unimplemented!("not used")
    }
    fn serve_card(&self, card: goat2_contracts::ThreadCard) -> goat2_contracts::ThreadCard {
        card
    }
    fn peer_dialer(&self) -> Option<Arc<dyn PeerDialer>> {
        Some(self.dialer.clone())
    }
    async fn remote_panel_rpc(
        &self,
        machine: &MachineRef,
        _frame: ClientFrame,
    ) -> Result<(Value, MachineRef), CommandError> {
        self.rpc_calls.fetch_add(1, Ordering::SeqCst);
        Ok((Value::Null, machine.clone()))
    }
}

fn remote_machine() -> MachineRef {
    serde_json::from_value(serde_json::json!({
        "nodeId": "device-remote-1",
        "name": "Remote Box"
    }))
    .expect("machine ref")
}

#[tokio::test]
async fn remote_terminal_input_queue_overflow_returns_terminal_error_without_rpc_fallback() {
    let gate = Arc::new(Notify::new());
    let rpc_calls = Arc::new(AtomicUsize::new(0));
    let host: Arc<dyn WsHost> = Arc::new(RemotePanelTestHost {
        dialer: Arc::new(StallingDialer { gate: gate.clone() }),
        rpc_calls: rpc_calls.clone(),
    });
    let (raw_tx, mut rx) = mpsc::unbounded_channel();
    let tx = Tx::new(raw_tx, 1 << 20);
    let mut conn = RemotePanelConn::default();
    let mut subs = HashMap::new();
    let machine = remote_machine();
    let thread_id = ThreadId::from("thr-term-1");

    handle_ui_frame(
        ClientFrame::SubscribeTerminal {
            sub_id: "sub-term-1".into(),
            terminal_id: "term-1".into(),
            after: None,
            cols: 80,
            rows: 24,
            thread_id: Some(thread_id.clone()),
            machine: Some(machine.clone()),
            resize_notifications: None,
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );

    for i in 0..300 {
        handle_ui_frame(
            ClientFrame::TerminalInput {
                terminal_id: "term-1".into(),
                data: format!("k{i}"),
                thread_id: Some(thread_id.clone()),
                machine: Some(machine.clone()),
            },
            &host,
            &tx,
            &mut conn,
            &mut subs,
        );
    }

    // Let any accidental fallback tasks settle.
    tokio::task::yield_now().await;

    let mut overflow_errors = 0usize;
    while let Ok(tagged) = rx.try_recv() {
        let v: Value = serde_json::from_str(&tagged.into_text()).expect("json frame");
        if v["type"] == "error" && v["code"] == "terminal_error" {
            let msg = v["message"].as_str().unwrap_or("");
            assert!(
                msg.contains(crate::terminal::ws::INPUT_OVERFLOW),
                "unexpected error: {v}"
            );
            overflow_errors += 1;
        }
    }
    assert_eq!(
        overflow_errors, 1,
        "expected bounded terminal queue (cap 256) to emit one overflow error and suppress trailing paste chunks"
    );
    assert_eq!(
        rpc_calls.load(Ordering::SeqCst),
        0,
        "full terminal stream queue must NOT fall back to spawning remote_panel_rpc"
    );
    subs.clear();
    gate.notify_waiters();
}

#[tokio::test]
async fn remote_live_view_input_queue_overflow_returns_overloaded() {
    let gate = Arc::new(Notify::new());
    let rpc_calls = Arc::new(AtomicUsize::new(0));
    let host: Arc<dyn WsHost> = Arc::new(RemotePanelTestHost {
        dialer: Arc::new(StallingDialer { gate: gate.clone() }),
        rpc_calls,
    });
    let (raw_tx, mut rx) = mpsc::unbounded_channel();
    let tx = Tx::new(raw_tx, 1 << 20);
    let mut conn = RemotePanelConn::default();
    let mut subs = HashMap::new();
    let machine = remote_machine();
    let thread_id = ThreadId::from("thr-lv-1");

    handle_ui_frame(
        ClientFrame::SubscribePreviewFrames {
            sub_id: "sub-lv-1".into(),
            thread_id: thread_id.clone(),
            machine: Some(machine.clone()),
            surface: Some(PreviewFrameSurface::Browser),
            tab_id: None,
            bundle_id: None,
            target: None,
            max_width: None,
            frame_interval_ms: None,
            frame_cap: None,
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );

    for i in 0..80 {
        handle_ui_frame(
            ClientFrame::LiveViewInput {
                req_id: format!("req-in-{i}"),
                thread_id: thread_id.clone(),
                machine: Some(machine.clone()),
                surface: PreviewFrameSurface::Browser,
                tab_id: None,
                event: LiveViewInputEvent::Probe { x: 1, y: 1 },
            },
            &host,
            &tx,
            &mut conn,
            &mut subs,
        );
    }

    let mut overloaded = 0usize;
    while let Ok(tagged) = rx.try_recv() {
        let v: Value = serde_json::from_str(&tagged.into_text()).expect("json frame");
        if v["type"] == "command_result" && v["ok"] == false && v["error"]["reason"] == "overloaded"
        {
            overloaded += 1;
        }
    }
    assert_eq!(
        overloaded,
        80 - 64,
        "expected bounded live-view queue (cap 64) to reject excess inputs with overloaded"
    );
    subs.clear();
    gate.notify_waiters();
}

#[tokio::test]
async fn remote_terminal_resize_overflow_and_live_view_priority_release_and_workspace_coalescing() {
    // 1. TerminalResize overflow on full bounded queue returns terminal_error with 0 RPC fallback.
    let gate = Arc::new(Notify::new());
    let rpc_calls = Arc::new(AtomicUsize::new(0));
    let host: Arc<dyn WsHost> = Arc::new(RemotePanelTestHost {
        dialer: Arc::new(StallingDialer { gate: gate.clone() }),
        rpc_calls: rpc_calls.clone(),
    });
    let (raw_tx, mut rx) = mpsc::unbounded_channel();
    let tx = Tx::new(raw_tx, 1 << 20);
    let mut conn = RemotePanelConn::default();
    let mut subs = HashMap::new();
    let machine = remote_machine();
    let thread_id = ThreadId::from("thr-bounds-2");

    handle_ui_frame(
        ClientFrame::SubscribeTerminal {
            sub_id: "sub-term-2".into(),
            terminal_id: "term-2".into(),
            after: None,
            cols: 80,
            rows: 24,
            thread_id: Some(thread_id.clone()),
            machine: Some(machine.clone()),
            resize_notifications: None,
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );
    for _ in 0..REMOTE_TERMINAL_CMD_QUEUE_CAP {
        handle_ui_frame(
            ClientFrame::TerminalInput {
                terminal_id: "term-2".into(),
                data: "a".into(),
                thread_id: Some(thread_id.clone()),
                machine: Some(machine.clone()),
            },
            &host,
            &tx,
            &mut conn,
            &mut subs,
        );
    }
    handle_ui_frame(
        ClientFrame::TerminalResize {
            terminal_id: "term-2".into(),
            cols: 120,
            rows: 40,
            thread_id: Some(thread_id.clone()),
            machine: Some(machine.clone()),
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );
    // Sending a second resize overwrites the parked slot out-of-band without erroring or RPC fallback.
    handle_ui_frame(
        ClientFrame::TerminalResize {
            terminal_id: "term-2".into(),
            cols: 140,
            rows: 50,
            thread_id: Some(thread_id.clone()),
            machine: Some(machine.clone()),
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );
    tokio::task::yield_now().await;
    assert!(
        rx.try_recv().is_err(),
        "resize on saturated input queue must park out-of-band without dropping or erroring"
    );
    let parked = conn
        .terminal_inputs
        .lock()
        .unwrap()
        .get(&(machine.node_id.clone(), "term-2".into()))
        .and_then(|(_, _, tx)| tx.pending_resize.lock().unwrap().clone());
    assert!(
        matches!(
            parked,
            Some(ClientFrame::TerminalResize {
                cols: 140,
                rows: 50,
                ..
            })
        ),
        "expected latest resize to coalesce in pending_resize slot, got {parked:?}"
    );
    assert_eq!(rpc_calls.load(Ordering::SeqCst), 0);

    // 2. LiveViewReleaseControl on saturated 64-slot queue uses priority slot and delivers ahead of inputs.
    let (cmd_tx, cmd_rx) = mpsc::channel(REMOTE_LIVE_VIEW_CMD_QUEUE_CAP);
    let priority_release = Arc::new(Mutex::new(None));
    let priority_notify = Arc::new(Notify::new());
    let key = (
        machine.node_id.clone(),
        thread_id.as_str().to_owned(),
        PreviewFrameSurface::Browser,
    );
    conn.preview_controls
        .lock()
        .unwrap()
        .entry(key.clone())
        .or_default()
        .push((
            "sub-lv-prio".into(),
            1,
            PreviewCommandTx {
                queue: cmd_tx,
                priority_release: priority_release.clone(),
                priority_notify: priority_notify.clone(),
            },
        ));
    for i in 0..REMOTE_LIVE_VIEW_CMD_QUEUE_CAP {
        assert!(route_remote_live_view_control(
            &conn,
            &tx,
            &machine,
            format!("in-{i}"),
            key.clone(),
            ClientFrame::LiveViewInput {
                req_id: format!("in-{i}"),
                thread_id: thread_id.clone(),
                machine: None,
                surface: PreviewFrameSurface::Browser,
                tab_id: None,
                event: LiveViewInputEvent::Probe { x: 1, y: 1 },
            },
            false,
        ));
    }
    assert!(
        route_remote_live_view_control(
            &conn,
            &tx,
            &machine,
            "rel-prio".into(),
            key.clone(),
            ClientFrame::LiveViewReleaseControl {
                req_id: "rel-prio".into(),
                client_request_id: "cid-rel-prio".into(),
                thread_id: thread_id.clone(),
                machine: None,
                surface: PreviewFrameSurface::Browser,
                tab_id: None,
            },
            true,
        ),
        "explicit release must succeed via 1-slot priority channel on full queue"
    );
    let mut cmds = StreamCommands::Preview {
        queue: cmd_rx,
        priority_release,
        priority_notify,
    };
    let first = cmds.recv().await.expect("priority release frame");
    assert_eq!(extract_live_view_req_id(&first), Some("rel-prio"));

    // A second priority release after the first was consumed must NOT emit a spurious error for the first.
    assert!(route_remote_live_view_control(
        &conn,
        &tx,
        &machine,
        "rel-prio-2".into(),
        key.clone(),
        ClientFrame::LiveViewReleaseControl {
            req_id: "rel-prio-2".into(),
            client_request_id: "cid-rel-prio-2".into(),
            thread_id: thread_id.clone(),
            machine: None,
            surface: PreviewFrameSurface::Browser,
            tab_id: None,
        },
        true,
    ));
    assert!(
        rx.try_recv().is_err(),
        "consumed priority release must not trigger spurious overloaded error on next release"
    );
    let second = cmds.recv().await.expect("second priority release frame");
    assert_eq!(extract_live_view_req_id(&second), Some("rel-prio-2"));

    // 3. Remote SubscribeWorkspace updates coalesce in O(1) watch slot to the latest folder set.
    let (ws_tx, ws_rx) = watch::channel(None);
    conn.workspace_updates
        .lock()
        .unwrap()
        .insert("sub-ws-1".into(), (machine.node_id.clone(), ws_tx));
    for i in 0..500 {
        handle_ui_frame(
            ClientFrame::SubscribeWorkspace {
                sub_id: "sub-ws-1".into(),
                cwd: "/repo".into(),
                directories: vec![format!("dir-{i}")],
                thread_id: Some(thread_id.clone()),
                machine: Some(machine.clone()),
            },
            &host,
            &tx,
            &mut conn,
            &mut subs,
        );
    }
    let mut ws_cmds = StreamCommands::Workspace(ws_rx);
    let latest = ws_cmds.recv().await.expect("coalesced workspace update");
    match latest {
        ClientFrame::SubscribeWorkspace { directories, .. } => {
            assert_eq!(directories, vec!["dir-499"]);
        }
        other => panic!("expected SubscribeWorkspace, got {other:?}"),
    }

    subs.clear();
    gate.notify_waiters();
}

/// A thread's machine that serves browser previews and hands each frame it reads to the test.
struct ReadingOwner(mpsc::UnboundedSender<Value>);

#[async_trait::async_trait]
impl PeerDialer for ReadingOwner {
    async fn open_rpc_stream(&self, _host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        use futures_util::{SinkExt as _, StreamExt as _};
        use tokio_tungstenite::tungstenite::Message;
        let (client, server) = tokio::io::duplex(64 * 1024);
        let read = self.0.clone();
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = HostFrame::MeshHello {
                hello: goat2_contracts::MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: vec![
                        MESH_CAP_UI_REMOTE_PANELS.into(),
                        MESH_CAP_UI_REMOTE_BROWSER_PREVIEW.into(),
                    ],
                    host_version: "test".into(),
                },
                machine: remote_machine(),
            };
            let hello = serde_json::to_string(&hello).unwrap();
            ws.send(Message::Text(hello.into())).await.unwrap();
            while let Some(Ok(message)) = ws.next().await {
                if let Message::Text(text) = message {
                    let _ = read.send(serde_json::from_str(&text).unwrap());
                }
            }
        });
        Ok(OpenedPeerStream {
            stream: crate::ws::peer::peer_io(Vec::new(), client),
            peer_node_id: "node-remote-1".into(),
            peer_name: "Remote Box".into(),
            expect_device: Some("device-remote-1".into()),
        })
    }
}

#[tokio::test]
async fn a_frame_cap_is_relayed_to_the_threads_machine() {
    let (read, mut frames) = mpsc::unbounded_channel();
    let host: Arc<dyn WsHost> = Arc::new(RemotePanelTestHost {
        dialer: Arc::new(ReadingOwner(read)),
        rpc_calls: Arc::default(),
    });
    let (raw_tx, _rx) = mpsc::unbounded_channel();
    // Dropping them would end the subscription.
    let (mut conn, mut subs) = (RemotePanelConn::default(), HashMap::new());
    let mut subscribe = serde_json::json!({
        "type": "subscribe_preview_frames", "subId": "pf", "threadId": "t", "machine": remote_machine(),
        "surface": "browser", "maxWidth": 1920, "frameCap": {"dpr": 2.0, "maxWidth": 1920, "maxBytes": 204800},
    });
    handle_ui_frame(
        serde_json::from_value(subscribe.clone()).unwrap(),
        &host,
        &Tx::new(raw_tx, 1 << 20),
        &mut conn,
        &mut subs,
    );
    let relayed = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame: Value = frames.recv().await.unwrap();
            if frame["type"] == "subscribe_preview_frames" {
                return frame;
            }
        }
    });
    subscribe.as_object_mut().unwrap().remove("machine");
    assert_eq!(relayed.await.expect("the subscription"), subscribe);
}

#[tokio::test]
async fn remote_terminal_commands_are_not_hol_blocked_while_tx_wait_drained_is_backpressured() {
    use futures_util::{SinkExt as _, StreamExt as _};
    use tokio_tungstenite::tungstenite::Message;

    struct TerminalOutputOwner {
        received_tx: mpsc::UnboundedSender<Value>,
        send_flood: Arc<Notify>,
    }

    #[async_trait::async_trait]
    impl PeerDialer for TerminalOutputOwner {
        async fn open_rpc_stream(&self, _host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            let (client, server) = tokio::io::duplex(64 * 1024);
            let received_tx = self.received_tx.clone();
            let send_flood = self.send_flood.clone();
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                let hello = HostFrame::MeshHello {
                    hello: goat2_contracts::MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: vec![MESH_CAP_UI_REMOTE_PANELS.into()],
                        host_version: "test".into(),
                    },
                    machine: remote_machine(),
                };
                ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                    .await
                    .unwrap();
                let Some(Ok(Message::Text(sub_text))) = ws.next().await else {
                    return;
                };
                let sub_val: Value = serde_json::from_str(&sub_text).unwrap();
                let _ = received_tx.send(sub_val);
                // Emit 2 large terminal_output frames so a tiny Tx cap fills past half and triggers wait_drained.
                for seq in 1..=2 {
                    let out = serde_json::json!({
                        "type": "terminal_output",
                        "subId": "sub-hol",
                        "terminalId": "term-hol",
                        "seq": seq,
                        "data": "x".repeat(256),
                    });
                    ws.send(Message::Text(out.to_string().into()))
                        .await
                        .unwrap();
                }
                send_flood.notify_one();
                while let Some(Ok(msg)) = ws.next().await {
                    if let Message::Text(text) = msg {
                        let _ = received_tx.send(serde_json::from_str(&text).unwrap());
                    }
                }
            });
            Ok(OpenedPeerStream {
                stream: crate::ws::peer::peer_io(Vec::new(), client),
                peer_node_id: "node-remote-1".into(),
                peer_name: "Remote Box".into(),
                expect_device: Some("device-remote-1".into()),
            })
        }
    }

    let (received_tx, mut received_rx) = mpsc::unbounded_channel();
    let send_flood = Arc::new(Notify::new());
    let host: Arc<dyn WsHost> = Arc::new(RemotePanelTestHost {
        dialer: Arc::new(TerminalOutputOwner {
            received_tx,
            send_flood: send_flood.clone(),
        }),
        rpc_calls: Arc::default(),
    });
    // Tiny Tx cap (64 bytes) and deliberately DO NOT drain rx so tx.has_burst_room() becomes false.
    let (raw_tx, mut rx) = mpsc::unbounded_channel();
    let tx = Tx::new(raw_tx, 64);
    let (mut conn, mut subs) = (RemotePanelConn::default(), HashMap::new());
    let machine = remote_machine();
    let thread_id = ThreadId::from("thr-hol");

    handle_ui_frame(
        ClientFrame::SubscribeTerminal {
            sub_id: "sub-hol".into(),
            terminal_id: "term-hol".into(),
            after: None,
            cols: 80,
            rows: 24,
            thread_id: Some(thread_id.clone()),
            machine: Some(machine.clone()),
            resize_notifications: None,
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );
    // Wait until subscribe reached peer and first output filled tx past cap/2.
    let sub_msg = tokio::time::timeout(Duration::from_secs(3), received_rx.recv())
        .await
        .expect("subscribe timeout")
        .expect("subscribe frame");
    assert_eq!(sub_msg["type"], "subscribe_terminal");
    send_flood.notified().await;
    // Wait for first terminal_output to sit in rx (never calling tx.release -> backpressured!).
    let first_out = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .expect("first output")
        .expect("frame");
    assert!(first_out.into_text().contains("terminal_output"));
    assert!(
        !tx.has_burst_room(),
        "tx must be backpressured (queued > cap/2) to reproduce wait_drained HoL"
    );

    // Send Ctrl+C while output is still backpressured: peer MUST receive it promptly!
    handle_ui_frame(
        ClientFrame::TerminalInput {
            terminal_id: "term-hol".into(),
            data: "\x03".into(),
            thread_id: Some(thread_id),
            machine: Some(machine),
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );
    let ctrl_c = tokio::time::timeout(Duration::from_secs(2), received_rx.recv())
        .await
        .expect("Ctrl+C must NOT be HoL-blocked by tx.wait_drained()")
        .expect("input frame");
    assert_eq!(ctrl_c["type"], "terminal_input");
    assert_eq!(ctrl_c["data"], "\x03");
    subs.clear();
}

#[tokio::test]
async fn standalone_remote_terminal_input_serializes_and_coalesces_without_rpc_storm() {
    struct GatedRpcHost {
        gate: Arc<Notify>,
        started_first: Arc<Notify>,
        in_flight: Arc<AtomicUsize>,
        max_in_flight: Arc<AtomicUsize>,
        calls: Arc<AtomicUsize>,
        recorded_data: Arc<Mutex<String>>,
        recorded_resizes: Arc<Mutex<Vec<(u16, u16)>>>,
    }

    #[async_trait::async_trait]
    impl WsHost for GatedRpcHost {
        fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }
        fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }
        fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
            tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
        }
        fn watch_project_clones(
            &self,
        ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
            tokio::sync::watch::channel(Vec::new()).1
        }
        fn watch_projects(
            &self,
        ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
            Ok(tokio::sync::watch::channel(Vec::new()).1)
        }
        fn ui_token(&self) -> String {
            "tok".into()
        }
        fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
            unreachable!("store unused in standalone fallback RPC test")
        }
        fn bots(&self) -> Vec<BotProfile> {
            Vec::new()
        }
        fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
            broadcast::channel(1).1
        }
        fn watch_thread(
            &self,
            _thread_id: &ThreadId,
        ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
            (broadcast::channel(1).1, Vec::new())
        }
        fn live_streams(&self, _thread_id: &ThreadId, _streams: &[u64]) -> HashSet<u64> {
            HashSet::new()
        }
        fn running_items(&self, _thread_id: &ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>> {
            Vec::new()
        }
        fn item_is_running(
            &self,
            _thread_id: &ThreadId,
            _item: &Arc<goat2_contracts::TurnItem>,
        ) -> bool {
            false
        }
        async fn command(&self, _command: Command) -> CommandReply {
            Err(command_error(
                Reason::NotAvailable,
                "unused in fallback RPC test",
            ))
        }
        fn serve_card(&self, card: goat2_contracts::ThreadCard) -> goat2_contracts::ThreadCard {
            card
        }
        async fn remote_panel_rpc(
            &self,
            machine: &MachineRef,
            frame: ClientFrame,
        ) -> Result<(Value, MachineRef), CommandError> {
            let cur = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_in_flight.fetch_max(cur, Ordering::SeqCst);
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                self.started_first.notify_one();
                self.gate.notified().await;
            }
            match frame {
                ClientFrame::TerminalInput { data, .. } => {
                    self.recorded_data.lock().unwrap().push_str(&data);
                }
                ClientFrame::TerminalResize { cols, rows, .. } => {
                    self.recorded_resizes.lock().unwrap().push((cols, rows));
                }
                _ => {}
            }
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            Ok((Value::Null, machine.clone()))
        }
    }

    let gate = Arc::new(Notify::new());
    let started_first = Arc::new(Notify::new());
    let max_in_flight = Arc::new(AtomicUsize::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let recorded_data = Arc::new(Mutex::new(String::new()));
    let recorded_resizes = Arc::new(Mutex::new(Vec::new()));
    let host: Arc<dyn WsHost> = Arc::new(GatedRpcHost {
        gate: gate.clone(),
        started_first: started_first.clone(),
        in_flight: Arc::new(AtomicUsize::new(0)),
        max_in_flight: max_in_flight.clone(),
        calls: calls.clone(),
        recorded_data: recorded_data.clone(),
        recorded_resizes: recorded_resizes.clone(),
    });
    let (raw_tx, _rx) = mpsc::unbounded_channel();
    let tx = Tx::new(raw_tx, 1 << 20);
    let mut conn = RemotePanelConn::default();
    let mut subs = HashMap::new();
    let machine = remote_machine();
    let thread_id = ThreadId::from("thr-storm");

    // First keystroke starts the single serialized RPC worker.
    handle_ui_frame(
        ClientFrame::TerminalInput {
            terminal_id: "term-storm".into(),
            data: "0".into(),
            thread_id: Some(thread_id.clone()),
            machine: Some(machine.clone()),
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );
    tokio::time::timeout(Duration::from_secs(2), started_first.notified())
        .await
        .expect("first RPC started");

    // Burst 49 more keystrokes + 20 resizes while the first RPC is in flight.
    let mut expected = String::from("0");
    for i in 1..50 {
        let ch = format!("{i},");
        expected.push_str(&ch);
        handle_ui_frame(
            ClientFrame::TerminalInput {
                terminal_id: "term-storm".into(),
                data: ch,
                thread_id: Some(thread_id.clone()),
                machine: Some(machine.clone()),
            },
            &host,
            &tx,
            &mut conn,
            &mut subs,
        );
    }
    for r in 0..20u16 {
        handle_ui_frame(
            ClientFrame::TerminalResize {
                terminal_id: "term-storm".into(),
                cols: 80 + r,
                rows: 24 + r,
                thread_id: Some(thread_id.clone()),
                machine: Some(machine.clone()),
            },
            &host,
            &tx,
            &mut conn,
            &mut subs,
        );
    }
    gate.notify_waiters();

    // Wait for recorded_data to match expected (bounded poll).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        if *recorded_data.lock().unwrap() == expected
            && !recorded_resizes.lock().unwrap().is_empty()
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for coalesced fallback delivery; got data={} resizes={:?}",
            recorded_data.lock().unwrap(),
            recorded_resizes.lock().unwrap()
        );
        tokio::task::yield_now().await;
    }

    assert_eq!(
        max_in_flight.load(Ordering::SeqCst),
        1,
        "standalone terminal fallback must serialize RPCs (max 1 in-flight), not storm"
    );
    assert!(
        calls.load(Ordering::SeqCst) <= 4,
        "expected coalesced RPC count <= 4 for 50 keystrokes + 20 resizes, got {}",
        calls.load(Ordering::SeqCst)
    );
    assert_eq!(*recorded_data.lock().unwrap(), expected);
    assert_eq!(
        recorded_resizes.lock().unwrap().last().copied(),
        Some((99, 43))
    );
}

#[tokio::test(start_paused = true)]
async fn remote_preview_command_write_on_stalled_socket_fails_closed_within_preview_silence() {
    use futures_util::SinkExt as _;
    use tokio_tungstenite::tungstenite::Message;

    struct StalledAfterHelloOwner {
        ready: Arc<Notify>,
        _keep_server: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    }

    #[async_trait::async_trait]
    impl PeerDialer for StalledAfterHelloOwner {
        async fn open_rpc_stream(&self, _host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            // Very small duplex buffer so writing commands fills it and stalls socket.send().
            let (client, server) = tokio::io::duplex(256);
            let ready = self.ready.clone();
            let handle = tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                let hello = HostFrame::MeshHello {
                    hello: goat2_contracts::MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: vec![
                            MESH_CAP_UI_REMOTE_PANELS.into(),
                            MESH_CAP_UI_REMOTE_BROWSER_PREVIEW.into(),
                            MESH_CAP_UI_REMOTE_LIVE_VIEW_CONTROL.into(),
                        ],
                        host_version: "test".into(),
                    },
                    machine: remote_machine(),
                };
                ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                    .await
                    .unwrap();
                // Read only the initial subscribe frame, then stop reading forever (black-holed TCP).
                let _ = ws.next().await;
                ready.notify_one();
                std::future::pending::<()>().await;
            });
            *self._keep_server.lock().unwrap() = Some(handle);
            Ok(OpenedPeerStream {
                stream: crate::ws::peer::peer_io(Vec::new(), client),
                peer_node_id: "node-remote-1".into(),
                peer_name: "Remote Box".into(),
                expect_device: Some("device-remote-1".into()),
            })
        }
    }

    let ready = Arc::new(Notify::new());
    let keep_server = Arc::new(Mutex::new(None));
    let host: Arc<dyn WsHost> = Arc::new(RemotePanelTestHost {
        dialer: Arc::new(StalledAfterHelloOwner {
            ready: ready.clone(),
            _keep_server: keep_server.clone(),
        }),
        rpc_calls: Arc::default(),
    });
    let (raw_tx, mut rx) = mpsc::unbounded_channel();
    let tx = Tx::new(raw_tx, 1 << 20);
    let (mut conn, mut subs) = (RemotePanelConn::default(), HashMap::new());
    let machine = remote_machine();
    let thread_id = ThreadId::from("thr-preview-stall");

    handle_ui_frame(
        ClientFrame::SubscribePreviewFrames {
            sub_id: "sub-prev-stall".into(),
            thread_id: thread_id.clone(),
            machine: Some(machine.clone()),
            surface: Some(PreviewFrameSurface::Browser),
            tab_id: None,
            bundle_id: None,
            target: None,
            max_width: None,
            frame_interval_ms: None,
            frame_cap: None,
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );
    ready.notified().await;

    // Queue multiple inputs to saturate the 256-byte duplex buffer so write_text stalls inside send().
    for i in 0..8 {
        handle_ui_frame(
            ClientFrame::LiveViewInput {
                req_id: format!("req-stall-{i}"),
                thread_id: thread_id.clone(),
                machine: Some(machine.clone()),
                surface: PreviewFrameSurface::Browser,
                tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new(
                    "tab-with-long-name-to-fill-256-byte-duplex-buffer",
                ),
                event: LiveViewInputEvent::Probe { x: 100, y: 200 },
            },
            &host,
            &tx,
            &mut conn,
            &mut subs,
        );
    }

    // Advance virtual time just past PREVIEW_SILENCE (3s) — well below write_message's 10s timeout.
    tokio::time::advance(panel_stream::PREVIEW_SILENCE + Duration::from_millis(150)).await;
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }

    let mut saw_unreachable = false;
    while let Ok(out) = rx.try_recv() {
        let txt = out.into_text();
        if txt.contains("\"remote_unreachable\"") {
            saw_unreachable = true;
        }
    }
    assert!(
        saw_unreachable,
        "stalled preview command write must fail closed within PREVIEW_SILENCE (3s), not wait 10s"
    );
    subs.clear();
    if let Some(h) = keep_server.lock().unwrap().take() {
        h.abort();
    }
}

#[tokio::test]
async fn dropping_remote_panel_sub_cleans_up_terminal_and_preview_registries() {
    let gate = Arc::new(Notify::new());
    let host: Arc<dyn WsHost> = Arc::new(RemotePanelTestHost {
        dialer: Arc::new(StallingDialer { gate: gate.clone() }),
        rpc_calls: Arc::default(),
    });
    let (raw_tx, _rx) = mpsc::unbounded_channel();
    let tx = Tx::new(raw_tx, 1 << 20);
    let mut conn = RemotePanelConn::default();
    let mut subs = HashMap::new();
    let machine = remote_machine();
    let thread_id = ThreadId::from("thr-drop-leak");

    handle_ui_frame(
        ClientFrame::SubscribeTerminal {
            sub_id: "sub-drop-term".into(),
            terminal_id: "term-drop".into(),
            after: None,
            cols: 80,
            rows: 24,
            thread_id: Some(thread_id.clone()),
            machine: Some(machine.clone()),
            resize_notifications: None,
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );
    handle_ui_frame(
        ClientFrame::SubscribePreviewFrames {
            sub_id: "sub-drop-prev".into(),
            thread_id,
            machine: Some(machine),
            surface: Some(PreviewFrameSurface::Browser),
            tab_id: None,
            bundle_id: None,
            target: None,
            max_width: None,
            frame_interval_ms: None,
            frame_cap: None,
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );
    assert!(!conn.terminal_inputs.lock().unwrap().is_empty());
    assert!(!conn.preview_controls.lock().unwrap().is_empty());

    // Drop Sub directly without calling conn.unsubscribe (simulating WS disconnect / sub replacement).
    subs.clear();
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }

    assert!(
        conn.terminal_inputs.lock().unwrap().is_empty(),
        "Sub::drop abort must clean up conn.terminal_inputs via RAII drop guard"
    );
    assert!(
        conn.preview_controls.lock().unwrap().is_empty(),
        "Sub::drop abort must clean up conn.preview_controls via RAII drop guard"
    );
    gate.notify_waiters();
}

#[tokio::test]
async fn resubscribing_same_sub_id_does_not_clobber_replacement_when_old_sub_drops() {
    let gate = Arc::new(Notify::new());
    let rpc_calls = Arc::new(AtomicUsize::new(0));
    let host: Arc<dyn WsHost> = Arc::new(RemotePanelTestHost {
        dialer: Arc::new(StallingDialer { gate: gate.clone() }),
        rpc_calls: rpc_calls.clone(),
    });
    let (raw_tx, mut rx) = mpsc::unbounded_channel();
    let tx = Tx::new(raw_tx, 1 << 20);
    let mut conn = RemotePanelConn::default();
    let mut subs = HashMap::new();
    let machine = remote_machine();
    let thread_id = ThreadId::from("thr-resub");

    // 1. Open terminal + preview subscriptions under fixed sub_ids.
    handle_ui_frame(
        ClientFrame::SubscribeTerminal {
            sub_id: "sub-term-same".into(),
            terminal_id: "term-same".into(),
            after: None,
            cols: 80,
            rows: 24,
            thread_id: Some(thread_id.clone()),
            machine: Some(machine.clone()),
            resize_notifications: None,
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );
    handle_ui_frame(
        ClientFrame::SubscribePreviewFrames {
            sub_id: "sub-prev-same".into(),
            thread_id: thread_id.clone(),
            machine: Some(machine.clone()),
            surface: Some(PreviewFrameSurface::Browser),
            tab_id: None,
            bundle_id: None,
            target: None,
            max_width: None,
            frame_interval_ms: None,
            frame_cap: None,
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );

    // 2. Re-subscribe with the EXACT SAME sub_ids (aborting T1 asynchronously, registering T2).
    handle_ui_frame(
        ClientFrame::SubscribeTerminal {
            sub_id: "sub-term-same".into(),
            terminal_id: "term-same".into(),
            after: None,
            cols: 100,
            rows: 30,
            thread_id: Some(thread_id.clone()),
            machine: Some(machine.clone()),
            resize_notifications: None,
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );
    handle_ui_frame(
        ClientFrame::SubscribePreviewFrames {
            sub_id: "sub-prev-same".into(),
            thread_id: thread_id.clone(),
            machine: Some(machine.clone()),
            surface: Some(PreviewFrameSurface::Browser),
            tab_id: None,
            bundle_id: None,
            target: None,
            max_width: Some(1280),
            frame_interval_ms: None,
            frame_cap: None,
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );

    // Let aborted T1 tasks drop their RAII guards.
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }

    assert!(
        conn.terminal_inputs
            .lock()
            .unwrap()
            .contains_key(&(machine.node_id.clone(), "term-same".into())),
        "aborted T1 TerminalSubGuard::drop must NOT delete replacement T2"
    );
    assert!(
        conn.preview_controls.lock().unwrap().contains_key(&(
            machine.node_id.clone(),
            thread_id.as_str().to_owned(),
            PreviewFrameSurface::Browser
        )),
        "aborted T1 PreviewSubGuard::drop must NOT delete replacement T2"
    );

    // Sending input to T2 must route over T2's live queue (0 RPC fallback) and T2 preview control must accept take-control.
    handle_ui_frame(
        ClientFrame::TerminalInput {
            terminal_id: "term-same".into(),
            data: "ls\n".into(),
            thread_id: Some(thread_id.clone()),
            machine: Some(machine.clone()),
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );
    handle_ui_frame(
        ClientFrame::LiveViewTakeControl {
            req_id: "req-take-t2".into(),
            client_request_id: "cid-take-t2".into(),
            thread_id,
            machine: Some(machine),
            surface: PreviewFrameSurface::Browser,
            tab_id: None,
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );
    tokio::task::yield_now().await;
    assert_eq!(rpc_calls.load(Ordering::SeqCst), 0);
    assert!(
        rx.try_recv().is_err(),
        "replacement T2 preview must accept take-control without 'Open remote live view' error"
    );

    subs.clear();
    gate.notify_waiters();
}

#[tokio::test]
async fn first_frame_oversized_standalone_terminal_input_latches_stopped_tombstone() {
    let gate = Arc::new(Notify::new());
    let rpc_calls = Arc::new(AtomicUsize::new(0));
    let host: Arc<dyn WsHost> = Arc::new(RemotePanelTestHost {
        dialer: Arc::new(StallingDialer { gate: gate.clone() }),
        rpc_calls: rpc_calls.clone(),
    });
    let (raw_tx, mut rx) = mpsc::unbounded_channel();
    let tx = Tx::new(raw_tx, 1 << 20);
    let mut conn = RemotePanelConn::default();
    let mut subs = HashMap::new();
    let machine = remote_machine();
    let thread_id = ThreadId::from("thr-first-ovf");

    // Chunk 1 exceeds 64 KiB cap with no prior worker -> emits INPUT_OVERFLOW and latches stopped.
    handle_ui_frame(
        ClientFrame::TerminalInput {
            terminal_id: "term-ovf".into(),
            data: "x".repeat(70 * 1024),
            thread_id: Some(thread_id.clone()),
            machine: Some(machine.clone()),
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );
    // Chunk 2 (trailing newline) must be suppressed, NOT delivered as a partial command.
    handle_ui_frame(
        ClientFrame::TerminalInput {
            terminal_id: "term-ovf".into(),
            data: "\n".into(),
            thread_id: Some(thread_id),
            machine: Some(machine),
        },
        &host,
        &tx,
        &mut conn,
        &mut subs,
    );
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }

    let first_err = rx.try_recv().expect("INPUT_OVERFLOW error");
    assert!(
        first_err
            .into_text()
            .contains(crate::terminal::ws::INPUT_OVERFLOW)
    );
    assert!(
        rx.try_recv().is_err(),
        "trailing chunk must be suppressed silently"
    );
    assert_eq!(
        rpc_calls.load(Ordering::SeqCst),
        0,
        "oversized first chunk and trailing newline must never execute RPC"
    );
    gate.notify_waiters();
}
