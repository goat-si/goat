// discipline-allow: test-bloat-ratio updates existing stream.rs harness tests whose production changes live in stream.rs and sibling modules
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

#[path = "wedge_tests.rs"]
mod wedge_tests;
