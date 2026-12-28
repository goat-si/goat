//! UI-to-peer thread subscriptions across two in-process hosts.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    ClientFrame, LogEvent, MachineRef, ModelSelection, RequestSecretDelivery, RequestSecretInput,
    SecretRequestKindKnown, ThreadId, ThreadKind, TurnItem,
};
use goat2_host::api::{
    BotProfile, Caller, CardUpdate, Command, CommandReply, McpHost, StreamingItem, SurfaceResult,
    ThreadLive, WsHost,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::mcp::remote_dispatch::{
    OpenedPeerStream, PeerDialer, PeerRpcRequest, PeerRpcResponse, RemoteDialError,
};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};
use goat2_host::ws::peer::{
    PEER_THREAD_PATH, Peer, PeerAccess, PeerIo, PeerRole, peer_io, peer_router, serve_peers,
};
use goat2_host::ws::{WsOptions, router};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

type UiSocket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

#[path = "remote_thread_view/branching.rs"]
mod branching;
#[path = "remote_thread_view/phone_answers.rs"]
mod phone_answers;
#[path = "remote_thread_view/prompt_suggestions.rs"]
mod prompt_suggestions;
#[path = "remote_thread_view/remote_vault.rs"]
mod remote_vault;
#[path = "remote_thread_view/sealed_answers.rs"]
mod sealed_answers;

// Only the Pen binding lookup is supplied by this wrapper. All storage and live state belong
// to the real host; PeerAccess and the actual peer endpoint still perform authorization.
struct BoundHost {
    host: Host,
    binding: Mutex<Option<String>>,
    /// What this owner answers a viewer's child_machines ask with.
    child_machines: Mutex<Vec<Value>>,
    artifact_subscribed: tokio::sync::Notify,
    tamper_artifact: std::sync::atomic::AtomicBool,
    cards: Arc<goat2_mesh::remote::RemoteCards>,
    fleet_machines: Arc<Mutex<Vec<MachineRef>>>,
}

#[async_trait]
impl WsHost for BoundHost {
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
        WsHost::watch_attention(&self.host)
    }

    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
        WsHost::watch_host_status(&self.host)
    }

    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        WsHost::watch_settings(&self.host)
    }

    fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        WsHost::watch_project_clones(&self.host)
    }

    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        WsHost::watch_projects(&self.host)
    }

    fn live_access(&self) -> Option<goat2_host_kit::live_access::LiveAccessFence> {
        WsHost::live_access(&self.host)
    }
    fn thread_child_machines(&self, _thread_id: &ThreadId, devices: &[String]) -> Vec<Value> {
        // As the real owner does: only the machines the ask named.
        self.child_machines
            .lock()
            .unwrap()
            .iter()
            .filter(|entry| {
                entry["machine"]["nodeId"]
                    .as_str()
                    .is_some_and(|id| devices.iter().any(|d| d == id))
            })
            .take(64)
            .cloned()
            .collect()
    }
    fn ui_token(&self) -> String {
        self.host.ui_token()
    }
    fn store(&self) -> Arc<dyn ThreadStore> {
        self.host.store().clone()
    }
    fn bots(&self) -> Vec<BotProfile> {
        self.host.bots()
    }
    fn watch_artifacts(
        &self,
    ) -> Option<broadcast::Receiver<goat2_host_ports::api::ArtifactUpdate>> {
        let rx = self.host.watch_artifacts();
        if rx.is_some() {
            self.artifact_subscribed.notify_one();
        }
        rx
    }
    fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
        self.host.watch_cards()
    }
    fn watch_thread(&self, id: &ThreadId) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
        self.host.watch_thread(id)
    }
    fn live_streams(&self, id: &ThreadId, streams: &[u64]) -> HashSet<u64> {
        WsHost::live_streams(&self.host, id, streams)
    }
    fn running_items(&self, id: &ThreadId) -> Vec<Arc<TurnItem>> {
        self.host.running_items(id)
    }
    fn item_is_running(&self, id: &ThreadId, item: &Arc<TurnItem>) -> bool {
        self.host.item_is_running(id, item)
    }
    fn prompt_suggestion(&self, id: &ThreadId) -> Option<goat2_contracts::PromptSuggestion> {
        WsHost::prompt_suggestion(&self.host, id)
    }
    async fn command(&self, command: Command) -> CommandReply {
        self.host.command(command).await
    }
    async fn command_from_phone_connection(
        &self,
        conn_id: u64,
        conn_alive: Arc<std::sync::atomic::AtomicBool>,
        command: Command,
    ) -> CommandReply {
        self.host
            .command_from_phone_connection(conn_id, conn_alive, command)
            .await
    }
    fn watch_inbox(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_host_ports::core::inbox_feed::InboxState>> {
        WsHost::watch_inbox(&self.host)
    }
    fn this_machine(&self) -> Option<MachineRef> {
        self.host.this_machine()
    }
    fn remote_cards(&self) -> Option<Arc<goat2_mesh::remote::RemoteCards>> {
        Some(self.cards.clone())
    }
    fn peer_dialer(&self) -> Option<Arc<dyn PeerDialer>> {
        self.host.peer_dialer()
    }
    fn fleet(&self) -> Option<Result<goat2_contracts::FleetSnapshot, String>> {
        let machines: Vec<_> = self
            .fleet_machines
            .lock()
            .unwrap()
            .iter()
            .map(|machine| json!({"status":{"machine":machine,"state":"online"}}))
            .collect();
        Some(Ok(
            serde_json::from_value(json!({"machines":machines})).unwrap()
        ))
    }
    async fn reserve_read(
        &self,
        key: &str,
        args: Value,
    ) -> Result<(), goat2_contracts::CommandError> {
        self.host.reserve_read(key, args).await
    }

    fn preview_frames(&self) -> Option<Arc<goat2_host::cua::live_frames::LiveFramesHub>> {
        WsHost::preview_frames(&self.host)
    }
    fn browser_preview_frames(
        &self,
    ) -> Option<Arc<goat2_host::screen::live_frames::BrowserLiveFramesHub>> {
        WsHost::browser_preview_frames(&self.host)
    }
    fn peer_device_id(&self, node: &str) -> Option<String> {
        if node == "node-a" {
            self.binding.lock().unwrap().clone()
        } else {
            None
        }
    }
    // Thread commands reach the owner on /mesh/rpc (ui_thread_control), run by the real host.
    async fn handle_peer_rpc(&self, peer: &Peer, request: PeerRpcRequest) -> PeerRpcResponse {
        WsHost::handle_peer_rpc(&self.host, peer, request).await
    }
    async fn handle_peer_rpc_with_access(
        &self,
        peer: &Peer,
        request: PeerRpcRequest,
        access: &Arc<PeerAccess>,
    ) -> PeerRpcResponse {
        let mut response =
            WsHost::handle_peer_rpc_with_access(&self.host, peer, request, access).await;
        if self
            .tamper_artifact
            .load(std::sync::atomic::Ordering::SeqCst)
            && let Some(text) = response
                .value
                .as_mut()
                .and_then(|v| v.pointer_mut("/Ok/artifactText/text"))
        {
            *text = json!("tampered");
        }
        response
    }
}

struct LoopbackDialer {
    streams: mpsc::Sender<(PeerIo, Peer)>,
    expected_device: Mutex<Option<String>>,
    online: std::sync::atomic::AtomicBool,
    /// Peer streams opened. In production each one is a goat2-pen pipe, a relay session and a Noise handshake
    /// (about 0.8 s, then 0.25 s for the WebSocket upgrade; scripts/remote-open-probe.py, 2026-12-04).
    dials: std::sync::atomic::AtomicUsize,
    /// The Pen node the dialer reports device-b bound to (production PenPeerDialer reports it; warm streams need it).
    binding: Mutex<Option<String>>,
    /// The next dial reaches a decoy owner instead: a correct hello, then it records the first frame and closes
    /// without answering (a warm stream that died before the click).
    decoy_next: std::sync::atomic::AtomicBool,
    decoy_got_frame: Arc<std::sync::atomic::AtomicBool>,
    decoy_done: Arc<tokio::sync::Notify>,
    /// The streams dialed so far, each through a link that cut() breaks (a Pen path drop: both ends see the
    /// stream end while the machine itself stays up).
    links: Mutex<Vec<tokio::task::AbortHandle>>,
}

impl LoopbackDialer {
    /// Drops every stream dialed so far, as a Pen relay or network path change does.
    fn cut(&self) {
        for link in self.links.lock().unwrap().drain(..) {
            link.abort();
        }
    }
}

fn decoy_owner(
    got_frame: Arc<std::sync::atomic::AtomicBool>,
    done: Arc<tokio::sync::Notify>,
) -> PeerIo {
    use goat2_contracts::{HostFrame, MeshHello};
    use goat2_host::ws::peer::{MESH_CAP_UI_THREAD_VIEW, MESH_MIN_PROTOCOL, MESH_PROTOCOL};
    let (client, server) = tokio::io::duplex(1 << 16);
    tokio::spawn(async move {
        let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
        let hello = HostFrame::MeshHello {
            hello: MeshHello {
                protocol_version: MESH_PROTOCOL,
                min_protocol_version: MESH_MIN_PROTOCOL,
                capabilities: vec![
                    MESH_CAP_UI_THREAD_VIEW.into(),
                    goat2_host::ws::peer::MESH_CAP_REMOTE_DISPATCH.into(),
                    goat2_host::ws::peer::MESH_CAP_UI_THREAD_CONTROL.into(),
                ],
                host_version: "decoy".into(),
            },
            machine: serde_json::from_value(json!({"nodeId":"device-b","name":"device-b"}))
                .unwrap(),
        };
        ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
            .await
            .unwrap();
        while let Some(Ok(message)) = ws.next().await {
            if matches!(message, Message::Text(_)) {
                got_frame.store(true, std::sync::atomic::Ordering::SeqCst);
                break;
            }
        }
        done.notify_one();
    });
    peer_io(Vec::new(), client)
}

#[async_trait]
impl PeerDialer for LoopbackDialer {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        if device_id == "device-b" {
            self.binding.lock().unwrap().clone()
        } else {
            None
        }
    }
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        if host != "device-b" || !self.online.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(RemoteDialError::UnknownPeer(host.to_owned()));
        }
        self.dials.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self
            .decoy_next
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Ok(OpenedPeerStream {
                stream: decoy_owner(self.decoy_got_frame.clone(), self.decoy_done.clone()),
                peer_node_id: "node-b".into(),
                peer_name: "B".into(),
                expect_device: self.expected_device.lock().unwrap().clone(),
            });
        }
        let (client, near) = tokio::io::duplex(1 << 16);
        let (mut far, server) = tokio::io::duplex(1 << 16);
        let mut near = near;
        let link = tokio::spawn(async move {
            let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
        });
        self.links.lock().unwrap().push(link.abort_handle());
        self.streams
            .send((
                peer_io(Vec::new(), server),
                Peer {
                    node_id: "node-a".into(),
                    name: "A".into(),
                },
            ))
            .await
            .map_err(|_| RemoteDialError::Unreachable("peer closed".into()))?;
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: "node-b".into(),
            peer_name: "B".into(),
            expect_device: self.expected_device.lock().unwrap().clone(),
        })
    }
}

struct TestHost {
    host: Host,
    fake: FakeEngine,
    _dir: tempfile::TempDir,
}

/// A fake computer-use window on a host (the Playwright fake): Private and its gate signal.
struct FakePreview {
    private: Arc<std::sync::atomic::AtomicBool>,
    signal: Arc<goat2_host::cua::live_frames::LiveStateSignal>,
}

async fn host_full(device: &str, preview: Option<&FakePreview>, artifacts: bool) -> TestHost {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        .with_worktree_runtime(std::sync::Arc::new(
            goat2_host::worktree::WorktreeRuntimeDispatch,
        ))
        .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
        .with_ws_remote(std::sync::Arc::new(goat2_host_ws::WsRemoteDispatch));
    opts.memory_sample = Duration::from_secs(3600);
    opts.artifacts_store_enabled = Some(artifacts);
    if let Some(preview) = preview {
        opts.preview_frames = Some(goat2_host::cua::live_frames::FakeE2eFrameSource::build_hub(
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            preview.private.clone(),
            preview.signal.clone(),
        ));
    }
    let store = LaneAStore::open(&path).unwrap().0;
    // Turns stay open until a test ends them (an agent run can then ask for a secret).
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    host.set_machine(serde_json::from_value(json!({"nodeId":device,"name":device})).unwrap());
    host.start(&[]).await.unwrap();
    TestHost {
        host,
        fake,
        _dir: dir,
    }
}

struct Mesh {
    a: TestHost,
    b: TestHost,
    bound: Arc<BoundHost>,
    access: Arc<PeerAccess>,
    cards: Arc<goat2_mesh::remote::RemoteCards>,
    fleet_machines: Arc<Mutex<Vec<MachineRef>>>,
    dialer: Arc<LoopbackDialer>,
    peer_server: tokio::task::JoinHandle<()>,
    ui_server: tokio::task::JoinHandle<()>,
    url: String,
    /// B's computer-use window (A has none).
    preview: FakePreview,
}

impl Mesh {
    async fn new() -> Self {
        Self::new_with_fleet(false).await
    }

    async fn new_with_fleet(locate: bool) -> Self {
        Self::new_with_fleet_cap(locate, goat2_mesh::remote::MAX_HOT_CARDS).await
    }

    async fn new_with_fleet_cap(locate: bool, card_cap: usize) -> Self {
        Self::new_full(locate, card_cap, false).await
    }

    /// Both hosts with the durable artifact store on (GOAT Artifacts P1-C).
    async fn with_artifacts() -> Self {
        Self::new_full(false, goat2_mesh::remote::MAX_HOT_CARDS, true).await
    }

    async fn new_full(locate: bool, card_cap: usize, artifacts: bool) -> Self {
        let cards =
            goat2_mesh::remote::RemoteCards::new(std::num::NonZeroUsize::new(card_cap).unwrap());
        let fleet_machines = Arc::new(Mutex::new(vec![MachineRef {
            node_id: "device-b".into(),
            name: "stale name".into(),
        }]));
        let preview = FakePreview {
            private: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            signal: goat2_host::cua::live_frames::LiveStateSignal::new(),
        };
        let a = host_full("device-a", None, artifacts).await;
        let b = host_full("device-b", Some(&preview), artifacts).await;
        let bound = Arc::new(BoundHost {
            fleet_machines: fleet_machines.clone(),
            cards: cards.clone(),
            host: b.host.clone(),
            binding: Mutex::new(Some("device-a".into())),
            child_machines: Mutex::new(Vec::new()),
            artifact_subscribed: tokio::sync::Notify::new(),
            tamper_artifact: std::sync::atomic::AtomicBool::new(false),
        });
        let access = PeerAccess::new("node-b");
        access.set_members(
            ["node-a".to_string(), "node-b".to_string()]
                .into_iter()
                .collect::<BTreeSet<_>>(),
        );
        let (streams, rx) = mpsc::channel(32);
        let peer_server = tokio::spawn(serve_peers(
            rx,
            peer_router(bound.clone(), access.clone(), WsOptions::default()),
        ));
        let dialer = Arc::new(LoopbackDialer {
            streams,
            expected_device: Mutex::new(Some("device-b".into())),
            online: std::sync::atomic::AtomicBool::new(true),
            dials: std::sync::atomic::AtomicUsize::new(0),
            binding: Mutex::new(None),
            decoy_next: std::sync::atomic::AtomicBool::new(false),
            decoy_got_frame: Arc::default(),
            decoy_done: Arc::default(),
            links: Mutex::default(),
        });
        a.host.set_peer_dialer(dialer.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let ui_host: Arc<dyn WsHost> = if locate {
            Arc::new(BoundHost {
                fleet_machines: fleet_machines.clone(),
                cards: cards.clone(),
                host: a.host.clone(),
                binding: Mutex::new(None),
                child_machines: Mutex::new(Vec::new()),
                artifact_subscribed: tokio::sync::Notify::new(),
                tamper_artifact: std::sync::atomic::AtomicBool::new(false),
            })
        } else {
            Arc::new(a.host.clone())
        };
        let app = router(ui_host);
        let ui_server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            a,
            b,
            bound,
            access,
            cards,
            fleet_machines,
            dialer,
            peer_server,
            ui_server,
            url,
            preview,
        }
    }

    async fn connect(&self) -> UiSocket {
        tokio_tungstenite::connect_async(format!("{}?token=ui-token", self.url))
            .await
            .unwrap()
            .0
    }

    async fn close(self) {
        self.a.host.shutdown().await;
        self.b.host.shutdown().await;
        self.peer_server.abort();
        self.ui_server.abort();
    }
}

async fn start_thread(host: &Host) -> ThreadId {
    start_thread_in(host, "/tmp").await
}

/// A user thread on `host` whose workspace is `cwd` (an absolute path on this platform when the
/// test reads files through it: the owner refuses a cwd that is not absolute, and `/tmp` is not on
/// Windows).
async fn start_thread_in(host: &Host, cwd: &str) -> ThreadId {
    host.command(ClientFrame::StartThread {
        additional_workspace_roots: None,
        attachments: None,
        context_records: None,
        interaction_mode: None,
        machine: None,
        req_id: "start".into(),
        client_request_id: "start".into(),
        kind: ThreadKind::User,
        title: Some("Remote".into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "test-model".into(),
            options: None,
        }),
        runtime_mode: None,
        cwd: Some(cwd.into()),
        text: None,
        mode: None,
        workspace_strategy: None,
        project_id: None,
    })
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

async fn rename(host: &Host, id: &ThreadId, title: &str, key: &str) {
    host.command(ClientFrame::RenameThread {
        machine: None,
        req_id: key.into(),
        client_request_id: key.into(),
        thread_id: id.clone(),
        title: title.into(),
    })
    .await
    .unwrap();
}

async fn send(ws: &mut UiSocket, frame: Value) {
    ws.send(Message::Text(frame.to_string().into()))
        .await
        .unwrap();
}

async fn receive(ws: &mut UiSocket) -> Value {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("frame deadline")
            .expect("socket open")
            .expect("valid websocket frame");
        if let Message::Text(text) = message {
            let value: Value = serde_json::from_str(&text).unwrap();
            if value["type"] == "ping" {
                send(ws, json!({"type":"pong", "at":value["at"]})).await;
            } else if value["type"] == "computer_use_state" {
                continue;
            } else {
                return value;
            }
        }
    }
}

fn remote() -> Value {
    json!({"nodeId":"device-b", "name":"stale display name"})
}

#[tokio::test]
async fn remote_replay_live_page_and_unsubscribe() {
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    assert!(mesh.a.host.store().card(&id).is_none());
    let store = mesh.b.host.store();
    let epoch = store.thread_epoch(&id).unwrap();
    let base = store.read_after(&id, 0).unwrap().last().unwrap().seq;
    store
        .append(
            &id,
            vec![
                LogEvent::ThreadChanged(Box::default()),
                LogEvent::ThreadChanged(Box::default()),
                LogEvent::ThreadChanged(Box::default()),
            ],
        )
        .unwrap();
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"subscribe_thread","subId":"s","threadId":id,"machine":remote(),"after":{"epoch":epoch,"seq":base}})).await;
    for seq in base + 1..=base + 3 {
        let frame = receive(&mut ws).await;
        assert_eq!(frame["type"], "thread_event", "{frame}");
        assert_eq!(frame["line"]["seq"], seq);
        assert_eq!(
            frame["machine"],
            json!({"nodeId":"device-b","name":"device-b"})
        );
    }
    let caught = receive(&mut ws).await;
    assert_eq!(caught["type"], "thread_caught_up");
    assert_eq!(caught["cursor"]["seq"], base + 3);
    assert_eq!(caught["machine"]["nodeId"], "device-b");
    // Resumed after a cursor: the view may still show a suggestion from before, and there is none now.
    let gone = receive(&mut ws).await;
    assert_eq!(gone["type"], "prompt_suggestion", "{gone}");
    assert_eq!(gone["suggestion"], Value::Null);

    rename(&mesh.b.host, &id, "Live rename", "rename-1").await;
    let live = receive(&mut ws).await;
    assert_eq!(live["type"], "thread_event");
    assert_eq!(live["line"]["seq"], base + 4);
    assert_eq!(live["machine"]["nodeId"], "device-b");

    send(&mut ws, json!({"type":"read_page","reqId":"page","threadId":id,"machine":remote(),"before":base + 4,"limit":2})).await;
    let page = receive(&mut ws).await;
    assert_eq!(page["type"], "page");
    assert_eq!(page["reqId"], "page");
    assert_eq!(page["threadId"], id.as_str());
    assert_eq!(page["machine"]["nodeId"], "device-b");
    assert_eq!(page["hasMore"], true);
    assert_eq!(
        page["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["seq"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![base + 2, base + 3]
    );

    send(&mut ws, json!({"type":"unsubscribe","subId":"s"})).await;
    // Reusing the id for a missing thread gives a barrier proving the unsubscribe was processed.
    send(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"missing","machine":remote()}),
    )
    .await;
    let missing = receive(&mut ws).await;
    assert_eq!(missing["reason"], "thread_missing", "{missing}");
    assert_eq!(missing["machine"]["nodeId"], "device-b");
    rename(&mesh.b.host, &id, "After unsubscribe", "rename-2").await;
    send(&mut ws, json!({"type":"read_page","reqId":"barrier","threadId":id,"machine":remote(),"before":base + 6,"limit":1})).await;
    let barrier = receive(&mut ws).await;
    assert_eq!(
        barrier["reqId"], "barrier",
        "old subscription delivered after unsubscribe: {barrier}"
    );
    assert_eq!(barrier["lines"][0]["seq"], base + 5);
    drop(ws);
    mesh.close().await;
}

/// P0 remote dispatch visible, review r2 P1: a person opens, through their own host A, a
/// coordinator that runs on B and launched a child on machine C. A keeps a card link to C while the
/// view is open (B links C only on its own host), from the thread_created item's targetMachine.
/// Perf-R6d: a page large enough to travel as a compressed binary frame between the hosts reaches
/// the UI whole (the viewer opted in from the owner's hello and decoded it).
#[tokio::test]
async fn a_large_remote_page_arrives_whole_through_a_compressed_frame() {
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    let store = mesh.b.host.store();
    store
        .append(
            &id,
            (0..150)
                .map(|_| LogEvent::ThreadChanged(Box::default()))
                .collect(),
        )
        .unwrap();
    let last = store.read_after(&id, 0).unwrap().last().unwrap().seq;
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"read_page","reqId":"big","threadId":id,"machine":remote(),"before":last + 1,"limit":150})).await;
    let page = receive(&mut ws).await;
    assert_eq!(page["type"], "page", "{page}");
    assert_eq!(page["reqId"], "big");
    let seqs: Vec<u64> = page["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, (last - 149..=last).collect::<Vec<_>>());
    assert!(
        page.to_string().len() > goat2_host::ws::peer::compression::MIN_COMPRESS_BYTES * 4,
        "large enough to be compressed"
    );
}

#[tokio::test]
async fn viewing_a_remote_coordinator_keeps_its_child_machines_linked_on_the_viewer_s_host() {
    use goat2_host::pen_links::{
        Bindings, IdentityAlerts, PeerTransport, PenLinks, TransportFuture,
    };
    use goat2_host::remote_links::RemoteLinks;

    struct Pending;
    impl PeerTransport for Pending {
        fn open(&self, _target: goat2_mesh::pen::ServiceTarget) -> TransportFuture {
            Box::pin(std::future::pending())
        }
    }
    let mesh = Mesh::new().await;
    let bindings = Arc::new(Bindings::in_memory());
    bindings
        .check_and_bind(
            "device-c",
            "cccccccccccccccccccccccccc",
            "2026-12-05T00:00:00Z",
        )
        .unwrap();
    let links = PenLinks::with_transport(
        Arc::new(Pending),
        "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    *mesh.a.host.pen_links_slot().lock().unwrap() = Some(links.clone());

    // The coordinator on B launched a child on C: its log holds the thread_created item.
    let id = start_thread(&mesh.b.host).await;
    let store = mesh.b.host.store();
    let epoch = store.thread_epoch(&id).unwrap();
    let base = store.read_after(&id, 0).unwrap().last().unwrap().seq;
    let mut line: Value = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/log_line/item_thread_created.json"
    ))
    .unwrap();
    line["item"]["threadId"] = json!(id.as_str());
    line["item"]["targetMachine"] = json!({"nodeId": "device-c", "name": "cc-02"});
    line["item"]["targetPeerNodeId"] = json!("cccccccccccccccccccccccccc");
    let line: goat2_contracts::LogLine = serde_json::from_value(line).unwrap();
    store.append(&id, vec![line.event]).unwrap();

    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"subscribe_thread","subId":"s","threadId":id,"machine":remote(),"after":{"epoch":epoch,"seq":base}})).await;
    let caught = caught_up(&mut ws, "s").await;
    assert_eq!(caught["machine"]["nodeId"], "device-b");
    until("A wants C while the coordinator is open", || {
        (links.child_machines() == ["device-c"]).then_some(())
    })
    .await;
    assert_eq!(
        links.interest_level("device-c"),
        goat2_contracts::MachineInterest::Visible
    );

    send(&mut ws, json!({"type":"unsubscribe","subId":"s"})).await;
    until("A releases C when the view closes", || {
        links.child_machines().is_empty().then_some(())
    })
    .await;
    drop(ws);
    links.stop();
    mesh.close().await;
}

/// P0 remote dispatch visible 2, review r1 P1: the viewer's host asks the owner, on the open
/// thread stream, for every machine the coordinator launched onto (its dispatch ledger), so a
/// launch older than the replayed tail, or before a resumed subscription's cursor, still keeps a
/// link; a machine the viewer's mesh has no binding for is ignored, and the answer never reaches
/// the UI.
#[tokio::test]
async fn a_remote_view_asks_the_owner_for_every_machine_the_coordinator_launched_onto() {
    use goat2_host::pen_links::{
        Bindings, IdentityAlerts, PeerTransport, PenLinks, TransportFuture,
    };
    use goat2_host::remote_links::RemoteLinks;

    struct Pending;
    impl PeerTransport for Pending {
        fn open(&self, _target: goat2_mesh::pen::ServiceTarget) -> TransportFuture {
            Box::pin(std::future::pending())
        }
    }
    let mesh = Mesh::new().await;
    let bindings = Arc::new(Bindings::in_memory());
    bindings
        .check_and_bind(
            "device-c",
            "cccccccccccccccccccccccccc",
            "2026-12-05T00:00:00Z",
        )
        .unwrap();
    let links = PenLinks::with_transport(
        Arc::new(Pending),
        "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    *mesh.a.host.pen_links_slot().lock().unwrap() = Some(links.clone());
    // B's ledger: 300 newer launches onto machines A's mesh does not know, then one onto C (bound on
    // A); B's history names none of them. A's ask names its bound machines, so unknown machines
    // never hide C (final review P2).
    let mut answer: Vec<Value> = (0..300)
        .map(|i| json!({"machine": {"nodeId": format!("device-z{i:03}"), "name": "Z"}, "at": "2026-12-05T01:00:00Z"}))
        .collect();
    answer.push(
        json!({"machine": {"nodeId": "device-c", "name": "cc-02"}, "at": "2026-11-20T00:00:00Z"}),
    );
    *mesh.bound.child_machines.lock().unwrap() = answer;
    let id = start_thread(&mesh.b.host).await;
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"subscribe_thread","subId":"s","threadId":id,"machine":remote(),"after":null})).await;
    caught_up(&mut ws, "s").await;
    until("A learns C from B's ledger", || {
        (links.child_machines() == ["device-c"]).then_some(())
    })
    .await;
    // The answer stays between the hosts: the next frame the UI sees is the page it asks for.
    send(&mut ws, json!({"type":"read_page","reqId":"page","threadId":id,"machine":remote(),"before":2,"limit":1})).await;
    let page = receive(&mut ws).await;
    assert_eq!(page["type"], "page", "{page}");

    send(&mut ws, json!({"type":"unsubscribe","subId":"s"})).await;
    until("A releases C when the view closes", || {
        links.child_machines().is_empty().then_some(())
    })
    .await;
    drop(ws);
    links.stop();
    mesh.close().await;
}

/// Opening a thread on another machine dials its owner once: the thread stream's own mesh_hello says whether the
/// owner serves remote thread views. A second dial only to read the capability list cost about 1 s per open over
/// the relay (owner P0, 2026-12-04: cc-06 first frame 2.33 s, of which 1.07 s was a /mesh/cards dial).
#[tokio::test]
async fn opening_a_remote_thread_dials_its_owner_once() {
    use std::sync::atomic::Ordering;
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"subscribe_thread","subId":"s","threadId":id,"machine":remote(),"after":null})).await;
    loop {
        let frame = receive(&mut ws).await;
        assert_ne!(frame["type"], "error", "{frame}");
        if frame["type"] == "thread_caught_up" {
            break;
        }
    }
    assert_eq!(
        mesh.dialer.dials.load(Ordering::SeqCst),
        1,
        "one peer stream per thread open"
    );
    send(&mut ws, json!({"type":"read_page","reqId":"page","threadId":id,"machine":remote(),"before":2,"limit":1})).await;
    let page = receive(&mut ws).await;
    assert_eq!(page["type"], "page", "{page}");
    assert_eq!(
        mesh.dialer.dials.load(Ordering::SeqCst),
        2,
        "one peer stream per page read"
    );
    drop(ws);
    mesh.close().await;
}

/// A machine the UI shows (focus or visible interest) keeps one warm thread stream, as GOAT 1 kept one connected
/// lease per environment (v1 packages/client-runtime/src/connection/connectedLease.ts:17-32): opening one of its
/// threads costs one round trip to the owner instead of a new Pen stream (about 1 s over the relay).
#[tokio::test]
async fn a_machine_the_ui_shows_opens_its_threads_on_a_warm_stream() {
    use std::sync::atomic::Ordering;
    let mesh = Mesh::new().await;
    *mesh.dialer.binding.lock().unwrap() = Some("node-b".into());
    let id = start_thread(&mesh.b.host).await;
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"set_machine_interest","reqId":"interest","clientRequestId":"interest","machine":remote(),"level":"visible"})).await;
    // The spare is dialed in the background as soon as the machine is shown.
    let until = tokio::time::Instant::now() + Duration::from_secs(10);
    while mesh.dialer.dials.load(Ordering::SeqCst) == 0 {
        assert!(
            tokio::time::Instant::now() < until,
            "no warm stream was dialed"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // From here the owner cannot be dialed: only the stream opened before the click can serve the open.
    mesh.dialer.online.store(false, Ordering::SeqCst);
    send(&mut ws, json!({"type":"subscribe_thread","subId":"s","threadId":id,"machine":remote(),"after":null})).await;
    loop {
        let frame = receive(&mut ws).await;
        if frame["reqId"] == "interest" {
            continue;
        }
        assert_ne!(frame["type"], "error", "{frame}");
        if frame["type"] == "thread_caught_up" {
            assert_eq!(frame["machine"]["nodeId"], "device-b");
            break;
        }
    }
    assert_eq!(
        mesh.dialer.dials.load(Ordering::SeqCst),
        1,
        "the open used the warm stream"
    );
    drop(ws);
    mesh.close().await;
}

async fn caught_up(ws: &mut UiSocket, sub: &str) -> Value {
    loop {
        let frame = receive(ws).await;
        if frame["subId"] != sub {
            continue;
        }
        assert_ne!(frame["type"], "error", "{frame}");
        if frame["type"] == "thread_caught_up" {
            return frame;
        }
    }
}

async fn first_dial(mesh: &Mesh) {
    let until = tokio::time::Instant::now() + Duration::from_secs(10);
    while mesh.dialer.dials.load(std::sync::atomic::Ordering::SeqCst) == 0 {
        assert!(
            tokio::time::Instant::now() < until,
            "no warm stream was dialed"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A warm stream that dies after the click, before its owner answered, is never what a person waits on: the open
/// falls back to a fresh stream (review of 429c7a85762: prove the taken spare's retry, without fixed sleeps).
#[tokio::test]
async fn a_warm_stream_that_died_falls_back_to_a_fresh_one() {
    use std::sync::atomic::Ordering;
    let mesh = Mesh::new().await;
    *mesh.dialer.binding.lock().unwrap() = Some("node-b".into());
    mesh.dialer.decoy_next.store(true, Ordering::SeqCst);
    let id = start_thread(&mesh.b.host).await;
    let mut ws = mesh.connect().await;
    // The interest dials the spare (the decoy); the open, handled after it on the same socket, takes it.
    send(&mut ws, json!({"type":"set_machine_interest","reqId":"interest","clientRequestId":"interest","machine":remote(),"level":"focus"})).await;
    send(&mut ws, json!({"type":"subscribe_thread","subId":"s","threadId":id,"machine":remote(),"after":null})).await;
    let caught = caught_up(&mut ws, "s").await;
    assert_eq!(caught["machine"]["nodeId"], "device-b");
    assert!(
        mesh.dialer.decoy_got_frame.load(Ordering::SeqCst),
        "the open was sent on the spare first"
    );
    drop(ws);
    mesh.close().await;
}

/// The line seqs a relayed thread frame carries.
fn line_seqs(frame: &Value) -> Vec<u64> {
    match frame["type"].as_str() {
        Some("thread_event") => frame["line"]["seq"].as_u64().into_iter().collect(),
        Some("thread_event_batch") => frame["lines"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|line| line["seq"].as_u64())
            .collect(),
        _ => Vec::new(),
    }
}

/// Owner bug 2026-12-11: a remote thread left open for a long time went blank with "<machine> is offline or
/// unreachable" while that machine was online, because one dropped Pen stream ended the view for good. The
/// person's host now dials the machine again and resumes after the last line it relayed: no error, no line twice.
#[tokio::test]
async fn a_dropped_stream_of_an_open_remote_thread_resumes_on_a_fresh_one() {
    use std::sync::atomic::Ordering;
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"subscribe_thread","subId":"s","threadId":id,"machine":remote(),"after":null})).await;
    let mut seen = BTreeSet::new();
    loop {
        let frame = receive(&mut ws).await;
        if frame["subId"] != "s" {
            continue;
        }
        assert_ne!(frame["type"], "error", "{frame}");
        seen.extend(line_seqs(&frame));
        if frame["type"] == "thread_caught_up" {
            break;
        }
    }
    rename(&mesh.b.host, &id, "Before the drop", "rename-1").await;
    loop {
        let frame = receive(&mut ws).await;
        if frame["subId"] == "s" && frame["type"] == "thread_event" {
            seen.extend(line_seqs(&frame));
            break;
        }
    }
    let newest = *seen.last().expect("lines before the drop");
    let dials = mesh.dialer.dials.load(Ordering::SeqCst);

    mesh.dialer.cut();
    rename(&mesh.b.host, &id, "After the drop", "rename-2").await;
    loop {
        let frame = receive(&mut ws).await;
        if frame["subId"] != "s" {
            continue;
        }
        assert_ne!(
            frame["type"], "error",
            "a dropped stream of a reachable machine ended the view: {frame}"
        );
        for seq in line_seqs(&frame) {
            assert!(seen.insert(seq), "line {seq} relayed twice: {frame}");
        }
        if seen.last().is_some_and(|last| *last > newest) {
            break;
        }
    }
    assert!(
        mesh.dialer.dials.load(Ordering::SeqCst) > dials,
        "the view resumed on a fresh stream"
    );
    drop(ws);
    mesh.close().await;
}

/// A machine whose streams drop as soon as they caught up is not dialed at the pace of a first re-dial forever,
/// and the view stays open: the waits double (250 ms, 500 ms, 1 s, 2 s).
#[tokio::test]
async fn streams_that_drop_after_every_catch_up_are_redialed_ever_more_slowly() {
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"subscribe_thread","subId":"s","threadId":id,"machine":remote(),"after":null})).await;
    caught_up(&mut ws, "s").await;
    let started = tokio::time::Instant::now();
    for _ in 0..4 {
        mesh.dialer.cut();
        caught_up(&mut ws, "s").await;
    }
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(3_750),
        "four dropped streams were replaced within {took:?}"
    );
    drop(ws);
    mesh.close().await;
}

/// The other side of the redial: a machine that stays away after its stream dropped is still reported offline
/// (after the bounded redials), and the view opens again once it is back.
#[tokio::test]
async fn a_dropped_stream_of_a_machine_that_stays_away_reports_it_offline() {
    use std::sync::atomic::Ordering;
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"subscribe_thread","subId":"s","threadId":id,"machine":remote(),"after":null})).await;
    caught_up(&mut ws, "s").await;

    mesh.dialer.online.store(false, Ordering::SeqCst);
    mesh.dialer.cut();
    let failed = loop {
        let frame = receive(&mut ws).await;
        if frame["subId"] == "s" {
            break frame;
        }
    };
    assert_eq!(failed["type"], "error", "{failed}");
    assert_eq!(failed["code"], "remote_unreachable", "{failed}");
    assert_eq!(
        failed["message"], "stale display name is offline or unreachable",
        "{failed}"
    );

    mesh.dialer.online.store(true, Ordering::SeqCst);
    send(&mut ws, json!({"type":"subscribe_thread","subId":"s2","threadId":id,"machine":remote(),"after":null})).await;
    caught_up(&mut ws, "s2").await;
    drop(ws);
    mesh.close().await;
}

/// A warm stream is handed out only while the device is still bound to the Pen node it was dialed on.
#[tokio::test]
async fn a_warm_stream_is_not_used_after_the_device_binding_changed() {
    use std::sync::atomic::Ordering;
    let mesh = Mesh::new().await;
    *mesh.dialer.binding.lock().unwrap() = Some("node-b".into());
    mesh.dialer.decoy_next.store(true, Ordering::SeqCst);
    let id = start_thread(&mesh.b.host).await;
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"set_machine_interest","reqId":"interest","clientRequestId":"interest","machine":remote(),"level":"visible"})).await;
    first_dial(&mesh).await;
    // device-b now belongs to another Pen node: the spare dialed to node-b must not serve it.
    *mesh.dialer.binding.lock().unwrap() = Some("node-c".into());
    send(&mut ws, json!({"type":"subscribe_thread","subId":"s","threadId":id,"machine":remote(),"after":null})).await;
    caught_up(&mut ws, "s").await;
    assert!(
        !mesh.dialer.decoy_got_frame.load(Ordering::SeqCst),
        "the spare dialed to node-b was not used"
    );
    drop(ws);
    mesh.close().await;
}
/// A peer bound to device-b whose hello names another machine is refused (review of 87518a15454, P2).
#[tokio::test]
async fn a_bound_peer_whose_hello_names_another_machine_is_refused() {
    use goat2_contracts::{HostFrame, MeshHello};
    use goat2_host::ws::peer::MESH_CAP_UI_THREAD_VIEW;
    struct Impostor;
    #[async_trait]
    impl PeerDialer for Impostor {
        async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            let (client, server) = tokio::io::duplex(1 << 16);
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                let hello = HostFrame::MeshHello {
                    hello: MeshHello {
                        protocol_version: goat2_host::ws::peer::MESH_PROTOCOL,
                        min_protocol_version: goat2_host::ws::peer::MESH_MIN_PROTOCOL,
                        capabilities: vec![MESH_CAP_UI_THREAD_VIEW.into()],
                        host_version: "test".into(),
                    },
                    machine: serde_json::from_value(json!({"nodeId":"device-x","name":"X"}))
                        .unwrap(),
                };
                ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                    .await
                    .unwrap();
                while let Some(Ok(_)) = ws.next().await {}
            });
            Ok(OpenedPeerStream {
                stream: peer_io(Vec::new(), client),
                peer_node_id: "node-b".into(),
                peer_name: "B".into(),
                expect_device: Some("device-b".into()),
            })
        }
    }
    let mesh = Mesh::new().await;
    mesh.a.host.set_peer_dialer(Arc::new(Impostor));
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"subscribe_thread","subId":"s","threadId":"t-remote","machine":remote(),"after":null})).await;
    let refused = receive(&mut ws).await;
    assert_eq!(
        (refused["subId"].as_str(), refused["code"].as_str()),
        (Some("s"), Some("remote_unreachable")),
        "{refused}"
    );
    drop(ws);
    mesh.close().await;
}

#[tokio::test]
async fn remote_requires_binding_membership_and_matching_identity_and_reports_offline() {
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    assert!(
        tokio_tungstenite::connect_async(format!("{}?token=wrong", mesh.url))
            .await
            .is_err()
    );
    let mut ws = mesh.connect().await;
    *mesh.bound.binding.lock().unwrap() = None;
    send(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"unbound","threadId":id,"machine":remote()}),
    )
    .await;
    let unbound = receive(&mut ws).await;
    assert_eq!(
        (unbound["subId"].as_str(), unbound["code"].as_str()),
        (Some("unbound"), Some("remote_unreachable"))
    );

    *mesh.bound.binding.lock().unwrap() = Some("device-a".into());
    mesh.access.revoke_member("node-a");
    send(&mut ws, json!({"type":"read_page","reqId":"nonmember","threadId":id,"machine":remote(),"before":2,"limit":1})).await;
    let denied = receive(&mut ws).await;
    assert_eq!(
        (denied["reqId"].as_str(), denied["code"].as_str()),
        (Some("nonmember"), Some("remote_unreachable"))
    );
    mesh.access.set_members(
        ["node-a".to_string(), "node-b".to_string()]
            .into_iter()
            .collect(),
    );

    *mesh.dialer.expected_device.lock().unwrap() = Some("different-device".into());
    send(&mut ws, json!({"type":"subscribe_thread","subId":"wrong-identity","threadId":id,"machine":remote()})).await;
    let wrong = receive(&mut ws).await;
    assert_eq!(
        (wrong["subId"].as_str(), wrong["code"].as_str()),
        (Some("wrong-identity"), Some("remote_unreachable"))
    );

    *mesh.dialer.expected_device.lock().unwrap() = Some("device-b".into());
    mesh.dialer
        .online
        .store(false, std::sync::atomic::Ordering::SeqCst);
    send(&mut ws, json!({"type":"read_page","reqId":"offline","threadId":id,"machine":remote(),"before":2,"limit":1})).await;
    let offline = receive(&mut ws).await;
    assert_eq!(
        (offline["reqId"].as_str(), offline["code"].as_str()),
        (Some("offline"), Some("remote_unreachable"))
    );

    // An older peer serves the cards path but does not advertise the thread capability.
    let (old_streams, old_rx) = mpsc::channel(8);
    let old_router = axum::Router::new().route(
        goat2_host::ws::peer::PEER_CARDS_PATH,
        axum::routing::get(|ws: axum::extract::WebSocketUpgrade| async move {
            ws.on_upgrade(|mut socket| async move {
                let hello = json!({"type":"mesh_hello","machine":{"nodeId":"device-b","name":"device-b"},
                    "hello":{"protocolVersion":1,"minProtocolVersion":1,"capabilities":["cards"],"hostVersion":"old"}});
                let _ = socket.send(axum::extract::ws::Message::Text(hello.to_string().into())).await;
            })
        }),
    );
    let old_server = tokio::spawn(serve_peers(old_rx, old_router));
    mesh.a.host.set_peer_dialer(Arc::new(LoopbackDialer {
        streams: old_streams,
        expected_device: Mutex::new(Some("device-b".into())),
        online: std::sync::atomic::AtomicBool::new(true),
        dials: std::sync::atomic::AtomicUsize::new(0),
        binding: Mutex::new(None),
        decoy_next: std::sync::atomic::AtomicBool::new(false),
        decoy_got_frame: Arc::default(),
        decoy_done: Arc::default(),
        links: Mutex::default(),
    }));
    send(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"old","threadId":id,"machine":remote()}),
    )
    .await;
    let old = receive(&mut ws).await;
    assert_eq!(
        (old["subId"].as_str(), old["code"].as_str()),
        (Some("old"), Some("remote_outdated"))
    );
    assert_eq!(
        old["message"],
        "stale display name runs an older GOAT 2; update it to open its threads"
    );
    old_server.abort();

    // The peer-only route cannot be reached through the UI listener, even with its UI token.
    let peer_url = mesh.url.replace("/ws", PEER_THREAD_PATH);
    assert!(
        tokio_tungstenite::connect_async(format!("{peer_url}?token=ui-token"))
            .await
            .is_err()
    );
    drop(ws);
    mesh.close().await;
}

async fn command_result(ws: &mut UiSocket, req_id: &str) -> Value {
    loop {
        let frame = receive(ws).await;
        if frame["type"] == "command_result" && frame["reqId"] == req_id {
            return frame;
        }
    }
}

/// ui_thread_control.commands/1: a person's rename and model/mode change of a thread that lives on another machine
/// run on that machine (its card changes), never on this host (which has no such thread).
#[tokio::test]
async fn remote_thread_commands_run_on_the_owner() {
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    assert!(mesh.a.host.store().card(&id).is_none());
    let mut ws = mesh.connect().await;

    send(&mut ws, json!({"type":"rename_thread","reqId":"rename","clientRequestId":"rename-key","threadId":id,"machine":remote(),"title":"Renamed from A"})).await;
    let renamed = command_result(&mut ws, "rename").await;
    assert_eq!(renamed["ok"], true, "{renamed}");
    assert_eq!(
        mesh.b.host.store().card(&id).unwrap().title,
        "Renamed from A"
    );

    send(&mut ws, json!({"type":"change_thread","reqId":"mode","clientRequestId":"mode-key","threadId":id,"machine":remote(),"runtimeMode":"approval-required"})).await;
    let changed = command_result(&mut ws, "mode").await;
    assert_eq!(changed["ok"], true, "{changed}");
    let card = serde_json::to_value(mesh.b.host.store().card(&id).unwrap()).unwrap();
    assert_eq!(card["engine"]["runtimeMode"], "approval-required", "{card}");

    // Nothing landed on this host.
    assert!(mesh.a.host.store().card(&id).is_none());
    drop(ws);
    mesh.close().await;
}

#[tokio::test]
async fn workspace_controls_reach_the_thread_owner() {
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    let mut ws = mesh.connect().await;
    let status = mesh.b.host.command(serde_json::from_value(json!({
        "type":"get_thread_workspace_status","reqId":"owner-status","clientRequestId":"owner-status","threadId":id
    })).unwrap()).await.unwrap();
    send(&mut ws, json!({"type":"get_thread_workspace_status","reqId":"remote-status","clientRequestId":"remote-status","threadId":id,"machine":remote()})).await;
    let remote_status = command_result(&mut ws, "remote-status").await;
    assert_eq!(remote_status["ok"], true, "{remote_status}");
    assert_eq!(
        remote_status["value"]["threadWorkspaceStatus"],
        serde_json::to_value(status.thread_workspace_status.unwrap()).unwrap()
    );
    for (req, extra) in [
        ("restore_thread_workspace", json!({"mode":"restore"})),
        ("handoff_worktree", json!({"branch":"topic"})),
        // Its folder is no worktree of its own: the owner's own check refuses it, before any stop.
        ("offload_thread", json!({"sourceNodeId":"device-b"})),
    ] {
        let mut frame =
            json!({"type":req,"reqId":req,"clientRequestId":req,"threadId":id,"machine":remote()});
        frame
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let mut local_frame = frame.clone();
        local_frame.as_object_mut().unwrap().remove("machine");
        local_frame["clientRequestId"] = json!(format!("owner-{req}"));
        let owner_error = mesh
            .b
            .host
            .command(serde_json::from_value(local_frame).unwrap())
            .await
            .unwrap_err();
        send(&mut ws, frame).await;
        let answer = command_result(&mut ws, req).await;
        assert_eq!(answer["ok"], false, "{answer}");
        assert_eq!(answer["error"]["reason"], owner_error.reason, "{answer}");
        assert_eq!(answer["error"]["message"], owner_error.message, "{answer}");
        if req == "offload_thread" {
            assert!(owner_error.message.contains("cannot move"), "{answer}");
        }
    }
    // The owner lists and deletes: a target it does not have below that thread is its answer, not an error.
    for (req, extra) in [
        ("list", json!({})),
        ("delete", json!({"threads":[{"threadId":"t-none","seq":1}]})),
    ] {
        let mut frame = json!({
            "type":"delete_finished_threads","reqId":req,"clientRequestId":req,"threadId":id,"machine":remote(),
        });
        let extra = extra.as_object().unwrap().clone();
        frame.as_object_mut().unwrap().extend(extra);
        send(&mut ws, frame).await;
        let answer = command_result(&mut ws, req).await;
        assert_eq!(answer["ok"], true, "{answer}");
        let cleanup = &answer["value"]["threadCleanup"];
        assert_eq!(cleanup["threadId"], json!(id), "{answer}");
        let states: Vec<_> = cleanup["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["state"].clone())
            .collect();
        assert_eq!(
            states,
            if req == "list" {
                vec![]
            } else {
                vec![json!("failed")]
            },
            "{answer}"
        );
    }
    drop(ws);
    mesh.close().await;
}

#[test]
fn remote_workspace_controls_preserve_phone_scopes() {
    use goat2_host::ws::phone::phone_frame_allowed_for_scopes;
    for (kind, extra, scope) in [
        (
            "get_thread_workspace_status",
            json!({}),
            "orchestration:read",
        ),
        (
            "restore_thread_workspace",
            json!({"mode":"fresh"}),
            "orchestration:operate",
        ),
        (
            "change_thread_workspace",
            json!({"workspaceStrategy":{"type":"root"}}),
            "source-control:write",
        ),
        (
            "handoff_worktree",
            json!({"branch":"topic"}),
            "orchestration:operate",
        ),
    ] {
        let mut value = json!({"type":kind,"reqId":"r","clientRequestId":"c","threadId":"t","machine":remote()});
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let frame: ClientFrame = serde_json::from_value(value).unwrap();
        assert!(!phone_frame_allowed_for_scopes(&frame, &["unrelated"]));
        assert!(phone_frame_allowed_for_scopes(&frame, &[scope]));
    }
}

#[tokio::test]
async fn remote_remove_worktree_requires_trust_and_removes_only_owned_checkout() {
    let mesh = Mesh::new().await;
    let repo = mesh.b._dir.path().join("workspace-repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = goat2_host_testkit::git()
            .args([
                "-c",
                "user.name=GOAT Test",
                "-c",
                "user.email=test@goat.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("README"), "test\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "initial"]);
    let project = mesh.b.host.command(serde_json::from_value(json!({"type":"create_project","reqId":"project","clientRequestId":"project","title":"repo","workspaceRoot":repo})).unwrap()).await.unwrap().project_created.unwrap().project.id;
    let id = mesh.b.host.command(serde_json::from_value(json!({"type":"start_thread","reqId":"ws-start","clientRequestId":"ws-start","kind":"user","title":"Workspace owner","cwd":repo,"projectId":project,"modelSelection":{"instanceId":"codex","model":"test-model"},"runtimeMode":"full-access"})).unwrap()).await.unwrap().thread_id.unwrap();
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"handoff_worktree","reqId":"handoff-rm","clientRequestId":"handoff-rm","threadId":id,"machine":remote(),"branch":"feature/remove","baseRef":"main","startFromOrigin":false})).await;
    let handoff = command_result(&mut ws, "handoff-rm").await;
    assert_eq!(handoff["ok"], true, "{handoff}");
    let path = std::path::PathBuf::from(
        handoff["value"]["worktreeHandoff"]["worktreePath"]
            .as_str()
            .unwrap(),
    );
    let lookalike = mesh.b._dir.path().join("unmanaged-lookalike");
    git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "lookalike",
        lookalike.to_str().unwrap(),
        "main",
    ]);
    for (req, role) in [("worker-rm", PeerRole::Worker)] {
        mesh.access.set_member_role("node-a", role);
        send(&mut ws, json!({"type":"remove_worktree","reqId":req,"clientRequestId":req,"threadId":id,"machine":remote()})).await;
        let denied = command_result(&mut ws, req).await;
        assert_eq!(denied["ok"], false, "{denied}");
        assert_eq!(denied["error"]["reason"], "not_allowed", "{denied}");
        assert!(path.is_dir());
    }
    mesh.access.set_member_role("node-a", PeerRole::Peer);
    mesh.access
        .set_members(["node-b".to_string()].into_iter().collect());
    send(&mut ws, json!({"type":"remove_worktree","reqId":"no-access-rm","clientRequestId":"no-access-rm","threadId":id,"machine":remote()})).await;
    let denied = command_result(&mut ws, "no-access-rm").await;
    assert_eq!(denied["ok"], false, "{denied}");
    assert!(path.is_dir());
    mesh.access.set_members(
        ["node-a".to_string(), "node-b".to_string()]
            .into_iter()
            .collect(),
    );
    let other = mesh.b.host.command(serde_json::from_value(json!({"type":"start_thread","reqId":"outside-start","clientRequestId":"outside-start","kind":"user","title":"Outside","cwd":repo,"projectId":project,"modelSelection":{"instanceId":"codex","model":"test-model"},"runtimeMode":"full-access"})).unwrap()).await.unwrap().thread_id.unwrap();
    mesh.b.host.command(serde_json::from_value(json!({"type":"change_thread_workspace","reqId":"outside-change","clientRequestId":"outside-change","threadId":other,"workspaceStrategy":{"type":"existing_worktree","worktreePath":lookalike,"branch":"lookalike"}})).unwrap()).await.unwrap();
    send(&mut ws, json!({"type":"remove_worktree","reqId":"outside-rm","clientRequestId":"outside-rm","threadId":other,"machine":remote()})).await;
    let outside = command_result(&mut ws, "outside-rm").await;
    assert_eq!(outside["ok"], false, "{outside}");
    assert_eq!(outside["error"]["reason"], "not_a_worktree", "{outside}");
    assert!(lookalike.is_dir());
    // Branch deletion is local-only. The owner rejects both options before removing
    // even a clean, GOAT-owned checkout for a fully trusted peer.
    for option in ["deleteBranch", "deleteUnsavedBranch"] {
        let frame = json!({"type":"remove_worktree","reqId":option,"clientRequestId":option,
            "threadId":id,"machine":remote(), (option):true});
        send(&mut ws, frame).await;
        let answer = command_result(&mut ws, option).await;
        assert_eq!(answer["error"]["code"], "failed_precondition", "{answer}");
        assert_eq!(
            answer["error"]["reason"], "remote_branch_delete_unsupported",
            "{answer}"
        );
        assert!(path.join("README").is_file());
        git(&["show-ref", "--verify", "refs/heads/feature/remove"]);
    }
    send(&mut ws, json!({"type":"remove_worktree","reqId":"trusted-rm","clientRequestId":"trusted-rm","threadId":id,"machine":remote()})).await;
    let removed = command_result(&mut ws, "trusted-rm").await;
    assert_eq!(removed["ok"], true, "{removed}");
    send(&mut ws, json!({"type":"remove_worktree","reqId":"replay-ok","clientRequestId":"trusted-rm","threadId":id,"machine":remote()})).await;
    let replay_ok = command_result(&mut ws, "replay-ok").await;
    assert_eq!(replay_ok["ok"], true, "{replay_ok}");
    assert_eq!(
        replay_ok["value"]["worktreeRemoval"],
        removed["value"]["worktreeRemoval"]
    );
    send(&mut ws, json!({"type":"remove_worktree","reqId":"replay-conflict","clientRequestId":"trusted-rm","threadId":id,"force":true,"machine":remote()})).await;
    let conflict = command_result(&mut ws, "replay-conflict").await;
    assert_eq!(
        conflict["error"]["reason"], "idempotency_conflict",
        "{conflict}"
    );
    // A receipt is not an authorization bypass after trust is revoked.
    mesh.access.set_member_role("node-a", PeerRole::Worker);
    send(&mut ws, json!({"type":"remove_worktree","reqId":"replay-denied","clientRequestId":"trusted-rm","threadId":id,"machine":remote()})).await;
    let replay = command_result(&mut ws, "replay-denied").await;
    assert_eq!(replay["error"]["reason"], "not_allowed", "{replay}");
    assert!(!path.exists(), "managed checkout must be removed on owner");
    assert!(lookalike.is_dir(), "unmanaged checkout must remain");
    drop(ws);
    mesh.close().await;
}

/// A goat.json project whose blocking setup script leaves a marker in the worktree (the setup
/// digest gate refuses it until a person approves the digest the refusal showed).
fn setup_script_project(dir: &std::path::Path) -> std::path::PathBuf {
    let root = dir.join("setup-project");
    std::fs::create_dir_all(&root).unwrap();
    let git = |args: &[&str]| {
        let out = goat2_host_testkit::git()
            .args([
                "-c",
                "user.name=GOAT Test",
                "-c",
                "user.email=test@goat.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "hello\n").unwrap();
    std::fs::write(
        root.join("goat.json"),
        r#"{"scripts":[{"name":"Setup","command":"echo prepared > .setup-done","runOnWorktreeCreate":true,"async":false}]}"#,
    )
    .unwrap();
    std::fs::write(root.join(".gitignore"), ".setup-done\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "init"]);
    root
}

/// The setup refusals with approval details in a thread's log on \`host\`: (run, shown digest).
fn shown_setup_refusals(host: &Host, id: &ThreadId) -> Vec<(goat2_contracts::RunId, String)> {
    host.store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::ItemCompleted(i) => match &i.item.body {
                goat2_contracts::TurnItemBody::WorkspacePreparation {
                    setup_script_approval: Some(shown),
                    ..
                } => Some((i.run_id.clone(), shown.digest.clone())),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn setup_preparation(host: &Host, id: &ThreadId) -> Option<goat2_contracts::WorktreePreparation> {
    host.store()
        .card(id)
        .and_then(|c| c.workspace)
        .and_then(|w| w.preparation)
}

fn setup_approved(data: &std::path::Path, root: &std::path::Path) -> bool {
    goat2_host::worktree::setup_script::ApprovedScriptDigests::load_from_data_dir_optional(data)
        .unwrap()
        .is_some_and(|store| store.expected_project_digest(root, "Setup").is_some())
}

/// Bounded wait for a condition (a real `git worktree add` and setup run, as the local Approve &
/// Run tests allow 60 s for); never a fixed sleep before a read.
async fn wait_until(what: &str, f: impl Fn() -> bool) {
    let start = std::time::Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "timed out waiting for: {what}"
        );
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait for the condition
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// ui_thread_control.worktree_scripts/1: a person on another machine approves the setup script a
/// refused worktree preparation on the thread's machine showed. The owner takes it only from a
/// full (owner-trusted) peer, and records it only for the refusal's run and the digest it showed
/// while the script still hashes to it; the approval lands in the owner's store, never this one's.
#[tokio::test]
async fn remote_approve_worktree_script_requires_trust_and_the_shown_digest() {
    let mesh = Mesh::new().await;
    let owner_data = mesh.b._dir.path().to_path_buf();
    let root = setup_script_project(&owner_data);
    let id = mesh.b.host.command(serde_json::from_value(json!({
        "type":"start_thread","reqId":"setup-start","clientRequestId":"setup-start","kind":"user",
        "cwd":root,"text":"work","modelSelection":{"instanceId":"codex","model":"test-model"},
        "workspaceStrategy":{"type":"worktree","baseRef":"main","startFromOrigin":false}
    })).unwrap()).await.unwrap().thread_id.unwrap();
    wait_until("the owner refuses the unapproved setup script", || {
        shown_setup_refusals(&mesh.b.host, &id).len() == 1
            && setup_preparation(&mesh.b.host, &id)
                == Some(goat2_contracts::WorktreePreparation::Failed)
    })
    .await;
    let (run, shown) = shown_setup_refusals(&mesh.b.host, &id).remove(0);
    let worktree = std::path::PathBuf::from(
        mesh.b
            .host
            .store()
            .card(&id)
            .unwrap()
            .workspace
            .unwrap()
            .worktree_path
            .unwrap(),
    );
    let approve = |req: &str, run: &str, digest: &str| {
        json!({"type":"approve_worktree_script","reqId":req,"clientRequestId":req,"threadId":id,
            "machine":remote(),"expectedRunId":run,"expectedDigest":digest})
    };
    let mut ws = mesh.connect().await;
    let refused = |answer: &Value| {
        assert_eq!(answer["ok"], false, "{answer}");
        assert!(
            !setup_approved(&owner_data, &root),
            "nothing approved: {answer}"
        );
        assert!(!worktree.join(".setup-done").exists(), "{answer}");
    };

    // A narrower peer role controls threads at most: it never approves code to run on the owner.
    mesh.access.set_member_role("node-a", PeerRole::Worker);
    send(&mut ws, approve("worker", run.as_str(), &shown)).await;
    let denied = command_result(&mut ws, "worker").await;
    refused(&denied);
    assert_eq!(denied["error"]["reason"], "not_allowed", "{denied}");
    // Nor does a machine that is no longer a member.
    mesh.access.set_member_role("node-a", PeerRole::Peer);
    mesh.access
        .set_members(["node-b".to_string()].into_iter().collect());
    send(&mut ws, approve("stranger", run.as_str(), &shown)).await;
    refused(&command_result(&mut ws, "stranger").await);
    mesh.access.set_members(
        ["node-a".to_string(), "node-b".to_string()]
            .into_iter()
            .collect(),
    );

    // A full peer still approves only the refusal it saw: not another run, not another digest.
    send(&mut ws, approve("stale", "prep-stale", &shown)).await;
    let stale = command_result(&mut ws, "stale").await;
    refused(&stale);
    assert_eq!(stale["error"]["reason"], "not_allowed", "{stale}");
    send(&mut ws, approve("forged", run.as_str(), &"0".repeat(64))).await;
    let forged = command_result(&mut ws, "forged").await;
    refused(&forged);
    assert_eq!(forged["error"]["reason"], "not_allowed", "{forged}");
    // The script changes on the owner after the card was drawn: the shown digest no longer matches.
    let goat_json = worktree.join("goat.json");
    let original = std::fs::read_to_string(&goat_json).unwrap();
    std::fs::write(
        &goat_json,
        original.replace("echo prepared", "echo tampered"),
    )
    .unwrap();
    send(&mut ws, approve("changed", run.as_str(), &shown)).await;
    let changed = command_result(&mut ws, "changed").await;
    refused(&changed);
    assert_eq!(changed["error"]["reason"], "not_allowed", "{changed}");
    std::fs::write(&goat_json, original).unwrap();

    // The person approves what they saw: the owner records it and runs the setup there.
    send(&mut ws, approve("approve", run.as_str(), &shown)).await;
    let approved = command_result(&mut ws, "approve").await;
    assert_eq!(approved["ok"], true, "{approved}");
    assert!(
        setup_approved(&owner_data, &root),
        "approval recorded on the owner"
    );
    assert!(
        !setup_approved(mesh.a._dir.path(), &root),
        "the sending host records nothing"
    );
    wait_until("the approved setup runs on the owner", || {
        worktree.join(".setup-done").is_file()
    })
    .await;
    // A lost reply is retried with the same key: the owner answers from its receipt for this peer,
    // and the same key with another digest is a conflict, never a second approval.
    send(
        &mut ws,
        json!({"type":"approve_worktree_script","reqId":"replay-ok","clientRequestId":"approve",
        "threadId":id,"machine":remote(),"expectedRunId":run,"expectedDigest":shown}),
    )
    .await;
    let replay_ok = command_result(&mut ws, "replay-ok").await;
    assert_eq!(replay_ok["ok"], true, "{replay_ok}");
    assert_eq!(replay_ok["value"]["deduped"], true, "{replay_ok}");
    send(&mut ws, json!({"type":"approve_worktree_script","reqId":"replay-conflict","clientRequestId":"approve",
        "threadId":id,"machine":remote(),"expectedRunId":run,"expectedDigest":"0".repeat(64)})).await;
    let conflict = command_result(&mut ws, "replay-conflict").await;
    assert_eq!(
        conflict["error"]["reason"], "idempotency_conflict",
        "{conflict}"
    );
    // A receipt is not an authorization bypass once trust is narrowed.
    mesh.access.set_member_role("node-a", PeerRole::Worker);
    send(
        &mut ws,
        json!({"type":"approve_worktree_script","reqId":"replay-denied","clientRequestId":"approve",
        "threadId":id,"machine":remote(),"expectedRunId":run,"expectedDigest":shown}),
    )
    .await;
    let replay = command_result(&mut ws, "replay-denied").await;
    assert_eq!(replay["error"]["reason"], "not_allowed", "{replay}");
    drop(ws);
    mesh.close().await;
}

#[tokio::test]
async fn workspace_controls_apply_and_replay_on_the_owner() {
    let mesh = Mesh::new().await;
    let repo = mesh.b._dir.path().join("workspace-repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = goat2_host_testkit::git()
            .args([
                "-c",
                "user.name=GOAT Test",
                "-c",
                "user.email=test@goat.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("README"), "test\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "initial"]);
    let project = mesh.b.host.command(serde_json::from_value(json!({"type":"create_project","reqId":"project","clientRequestId":"project","title":"repo","workspaceRoot":repo})).unwrap()).await.unwrap().project_created.unwrap().project.id;
    let id = mesh.b.host.command(serde_json::from_value(json!({"type":"start_thread","reqId":"ws-start","clientRequestId":"ws-start","kind":"user","title":"Workspace owner","cwd":repo,"projectId":project,"modelSelection":{"instanceId":"codex","model":"test-model"},"runtimeMode":"full-access"})).unwrap()).await.unwrap().thread_id.unwrap();
    mesh.a
        .host
        .store()
        .create(
            &id,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                title: "Colliding local thread".into(),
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
                follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                engine: goat2_contracts::EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "test-model".into(),
                        options: None,
                    },
                    runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                    cwd: "/tmp".into(),
                },
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    // A's own repository-identity sync may probe this card's folder at any point of the test and persist what it reads
    // (`checkout: {}` for /tmp, outside a git work tree; #6948). That is A's local write, so the comparison leaves out
    // the fields only that probe writes and still proves the remote controls never touched A's card.
    let local_card = || {
        let mut card = serde_json::to_value(mesh.a.host.store().card(&id).unwrap()).unwrap();
        for probed in ["checkout", "repositoryKey", "rootCommitSha"] {
            card.as_object_mut().unwrap().remove(probed);
        }
        card
    };
    let local_before = local_card();
    let mut ws = mesh.connect().await;
    let status_frame = json!({"type":"get_thread_workspace_status","reqId":"status","clientRequestId":"status-key","threadId":id,"machine":remote()});
    // A local owner's reservation under the same raw key cannot claim this peer's receipt.
    let local_reservation: ClientFrame = serde_json::from_value(json!({"type":"get_thread_workspace_status","reqId":"local-reservation","clientRequestId":"handoff-key","threadId":id})).unwrap();
    mesh.b.host.command(local_reservation).await.unwrap();
    send(&mut ws, status_frame.clone()).await;
    let before = command_result(&mut ws, "status").await;
    assert_eq!(
        before["value"]["threadWorkspaceStatus"]["state"], "none",
        "{before}"
    );
    let handoff = json!({"type":"handoff_worktree","reqId":"handoff","clientRequestId":"handoff-key","threadId":id,"machine":remote(),"branch":"feature/remote","baseRef":"main","startFromOrigin":false});
    send(&mut ws, handoff.clone()).await;
    let first = command_result(&mut ws, "handoff").await;
    assert_eq!(first["ok"], true, "{first}");
    let path = first["value"]["worktreeHandoff"]["worktreePath"]
        .as_str()
        .unwrap();
    assert!(std::path::Path::new(path).is_dir());
    let records = goat2_host::worktree::managed_record::load(mesh.b._dir.path()).unwrap();
    assert!(
        records
            .iter()
            .any(|record| goat2_host::worktree::managed_record::owns(
                record,
                std::path::Path::new(path)
            ))
    );
    send(&mut ws, handoff).await;
    let replay = command_result(&mut ws, "handoff").await;
    assert_eq!(
        replay["value"]["worktreeHandoff"],
        first["value"]["worktreeHandoff"]
    );
    send(&mut ws, status_frame.clone()).await;
    let present = command_result(&mut ws, "status").await;
    assert_eq!(
        present["value"]["threadWorkspaceStatus"]["state"], "present",
        "{present}"
    );
    git(&["worktree", "remove", path]);
    send(&mut ws, status_frame.clone()).await;
    let missing = command_result(&mut ws, "status").await;
    assert_eq!(
        missing["value"]["threadWorkspaceStatus"]["state"], "missing",
        "{missing}"
    );
    send(&mut ws, json!({"type":"restore_thread_workspace","reqId":"restore","clientRequestId":"restore-key","threadId":id,"machine":remote(),"mode":"fresh"})).await;
    let restored = command_result(&mut ws, "restore").await;
    assert_eq!(restored["ok"], true, "{restored}");
    let stale = json!({"type":"change_thread_workspace","reqId":"stale","clientRequestId":"stale-key","threadId":id,"machine":remote(),"workspaceStrategy":{"type":"root"},"expectedWorktreePath":"/not-the-owner-path"});
    let owner_before_stale = serde_json::to_value(mesh.b.host.store().card(&id).unwrap()).unwrap();
    let mut local_stale = stale.clone();
    local_stale.as_object_mut().unwrap().remove("machine");
    local_stale["clientRequestId"] = json!("owner-stale-key");
    let owner_error = mesh
        .b
        .host
        .command(serde_json::from_value(local_stale).unwrap())
        .await
        .unwrap_err();
    send(&mut ws, stale).await;
    let refusal = command_result(&mut ws, "stale").await;
    assert_eq!(refusal["error"]["reason"], owner_error.reason, "{refusal}");
    assert!(
        refusal["error"]["message"]
            .as_str()
            .unwrap()
            .contains("workspace changed"),
        "{refusal}"
    );
    assert_eq!(
        serde_json::to_value(mesh.b.host.store().card(&id).unwrap()).unwrap(),
        owner_before_stale
    );
    let phone_frame: ClientFrame = serde_json::from_value(json!({"type":"change_thread_workspace","reqId":"phone","clientRequestId":"phone-key","threadId":id,"machine":remote(),"workspaceStrategy":{"type":"worktree","baseRef":"main","branch":"phone-branch"}})).unwrap();
    let phone_error = WsHost::command_from_phone_connection(
        &mesh.a.host,
        1,
        Arc::new(std::sync::atomic::AtomicBool::new(true)),
        phone_frame,
    )
    .await
    .unwrap_err();
    assert_eq!(phone_error.reason, "invalid_request");
    send(&mut ws, json!({"type":"change_thread_workspace","reqId":"change","clientRequestId":"change-key","threadId":id,"machine":remote(),"workspaceStrategy":{"type":"root"}})).await;
    let changed = command_result(&mut ws, "change").await;
    assert_eq!(changed["ok"], true, "{changed}");
    let outside = mesh.b._dir.path().join("outside-worktree");
    let owner_change: ClientFrame = serde_json::from_value(json!({"type":"change_thread_workspace","reqId":"local-change","clientRequestId":"cached-key","threadId":id,"workspaceStrategy":{"type":"root"}})).unwrap();
    mesh.b.host.command(owner_change).await.unwrap();
    git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "phone-check",
        outside.to_str().unwrap(),
        "main",
    ]);
    let cached = json!({"type":"change_thread_workspace","reqId":"cached","clientRequestId":"cached-key","threadId":id,"machine":remote(),"workspaceStrategy":{"type":"existing_worktree","worktreePath":outside,"branch":"phone-check"}});
    send(&mut ws, cached.clone()).await;
    let cached_result = command_result(&mut ws, "cached").await;
    assert_eq!(cached_result["ok"], true, "{cached_result}");
    send(&mut ws, json!({"type":"change_thread_workspace","reqId":"back","clientRequestId":"back-key","threadId":id,"machine":remote(),"workspaceStrategy":{"type":"root"}})).await;
    let back = command_result(&mut ws, "back").await;
    assert_eq!(back["ok"], true, "{back}");
    let phone_cached: ClientFrame = serde_json::from_value(cached).unwrap();
    let denied = WsHost::command_from_phone_connection(
        &mesh.a.host,
        1,
        Arc::new(std::sync::atomic::AtomicBool::new(true)),
        phone_cached,
    )
    .await
    .unwrap_err();
    assert_eq!(denied.reason, "not_allowed");
    mesh.access.set_members(
        [
            "node-a".to_string(),
            "node-b".to_string(),
            "node-c".to_string(),
        ]
        .into_iter()
        .collect(),
    );
    let peer_c = Peer {
        node_id: "node-c".into(),
        name: "C".into(),
    };
    // C's incoming requests run in their own task, as B's real peer connection does.
    let call_as_c = |request| {
        let host = mesh.b.host.clone();
        let access = Arc::clone(&mesh.access);
        let peer = peer_c.clone();
        tokio::spawn(async move {
            WsHost::handle_peer_rpc_with_access(&host, &peer, request, &access).await
        })
    };
    let forged: PeerRpcRequest = serde_json::from_value(json!({"reqId":"forged","body":{"op":"ui_thread_control","fromPhone":true,"frame":{"type":"rename_thread","reqId":"f","clientRequestId":"f","threadId":id,"title":"forged"}}})).unwrap();
    let refused = call_as_c(forged).await.unwrap();
    assert!(!refused.ok);
    assert_eq!(refused.error.unwrap().reason, "invalid_request");
    let request = || {
        PeerRpcRequest {
        req_id: "peer-c".into(),
        body: serde_json::from_value(json!({"op":"ui_thread_control", "frame":{"type":"change_thread_workspace","reqId":"c","clientRequestId":"cached-key","threadId":id,"workspaceStrategy":{"type":"root"}}})).unwrap(),
        brain_fence: None,
    }
    };
    let answer = call_as_c(request()).await.unwrap();
    let first_c: CommandReply = serde_json::from_value(answer.value.unwrap()).unwrap();
    assert!(first_c.is_ok(), "{first_c:?}");
    let answer = call_as_c(request()).await.unwrap();
    let retry_c: CommandReply = serde_json::from_value(answer.value.unwrap()).unwrap();
    assert_eq!(retry_c.unwrap().deduped, Some(true));
    assert_eq!(local_card(), local_before);
    assert!(mesh.b.host.store().card(&id).is_some());
    drop(ws);
    mesh.close().await;
}

fn runtime_mode(host: &Host, id: &ThreadId) -> Value {
    serde_json::to_value(host.store().card(id).unwrap()).unwrap()["engine"]["runtimeMode"].clone()
}

/// Delete and archive through the shared classification (thread_commands DeleteArchive): a member the
/// owner lets only work (a worker, no ControlThreads/ManageThreads) archives and deletes nothing; a full
/// member archives, and the owner's thread is the one that changes.
#[tokio::test]
async fn only_a_full_member_archives_or_deletes_a_thread_on_another_machine() {
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    let mut ws = mesh.connect().await;

    mesh.access.set_member_role("node-a", PeerRole::Worker);
    send(&mut ws, json!({"type":"archive_thread","reqId":"w-arc","clientRequestId":"w-arc","threadId":id,"machine":remote(),"archived":true})).await;
    let refused = command_result(&mut ws, "w-arc").await;
    assert_eq!(refused["ok"], false, "{refused}");
    send(&mut ws, json!({"type":"delete_thread","reqId":"w-del","clientRequestId":"w-del","threadId":id,"machine":remote()})).await;
    let refused = command_result(&mut ws, "w-del").await;
    assert_eq!(refused["ok"], false, "{refused}");
    let card = mesh.b.host.store().card(&id).expect("still there");
    assert!(card.archived_at.is_none());

    mesh.access.set_member_role("node-a", PeerRole::Peer);
    send(&mut ws, json!({"type":"archive_thread","reqId":"arc","clientRequestId":"arc","threadId":id,"machine":remote(),"archived":true})).await;
    let archived = command_result(&mut ws, "arc").await;
    assert_eq!(archived["ok"], true, "{archived}");
    assert!(mesh.b.host.store().card(&id).unwrap().archived_at.is_some());
    assert!(mesh.a.host.store().card(&id).is_none());
    drop(ws);
    mesh.close().await;
}

const SECRET_CANARY: &str = "R1H5-REMOTE-SECRET-CANARY-5521";

fn secret_answer(req: &str, key: &str, thread: &Value) -> Value {
    json!({"type":"answer_secret_request","reqId":req,"clientRequestId":key,"threadId":thread,"machine":remote(),
        "requestId":"no-such-request","answer":{"type":"save","secret":SECRET_CANARY}})
}

/// Every file under `dir` that contains `needle`.
fn files_containing(dir: &std::path::Path, needle: &str) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        if path.is_dir() {
            stack.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
        } else if std::fs::read(&path)
            .is_ok_and(|bytes| bytes.windows(needle.len()).any(|w| w == needle.as_bytes()))
        {
            found.push(path);
        }
    }
    found
}

/// ui_thread_control.secret_answers/1: a person's answer to a secret request of a thread on
/// another machine goes to that machine and is judged there (its access rule, its requests), and
/// the value lands in neither host's files.
#[tokio::test]
async fn a_secret_answer_for_a_remote_thread_is_answered_by_its_machine_and_kept_nowhere() {
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    let thread = json!(id);
    let mut ws = mesh.connect().await;

    // A member the owner does not let control its threads: the owner closes the stream at the
    // frame (ws/peer.rs ControlThreads gate), which this host reports as an unknown outcome; an
    // answer handled here would never say that.
    mesh.access.set_member_role("node-a", PeerRole::Worker);
    send(&mut ws, secret_answer("worker", "worker-key", &thread)).await;
    let refused = command_result(&mut ws, "worker").await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["error"]["reason"], "unknown_outcome", "{refused}");
    assert!(!refused.to_string().contains(SECRET_CANARY), "{refused}");

    // A full member: the owner's own secret path answers (no such request on that thread).
    mesh.access.set_member_role("node-a", PeerRole::Peer);
    send(&mut ws, secret_answer("full", "full-key", &thread)).await;
    let answered = command_result(&mut ws, "full").await;
    assert_eq!(answered["ok"], false, "{answered}");
    for not in [
        "unknown_outcome",
        "not_allowed",
        "thread_not_found",
        "remote_outdated",
    ] {
        assert_ne!(answered["error"]["reason"], not, "{answered}");
    }
    assert!(!answered.to_string().contains(SECRET_CANARY), "{answered}");

    // The same request key on another command is not a dedupe conflict on this host: the answer
    // never entered its dedupe cache.
    send(&mut ws, json!({"type":"rename_thread","reqId":"rename","clientRequestId":"full-key","threadId":id,"machine":remote(),"title":"After the answer"})).await;
    let renamed = command_result(&mut ws, "rename").await;
    assert_eq!(renamed["ok"], true, "{renamed}");

    drop(ws);
    let (a_dir, b_dir) = (
        mesh.a._dir.path().to_path_buf(),
        mesh.b._dir.path().to_path_buf(),
    );
    mesh.close().await;
    assert_eq!(
        files_containing(&a_dir, SECRET_CANARY),
        Vec::<std::path::PathBuf>::new()
    );
    assert_eq!(
        files_containing(&b_dir, SECRET_CANARY),
        Vec::<std::path::PathBuf>::new()
    );
}

/// A run on the owner that asks for a secret, and the caller it asks with (as secret_answer.rs).
async fn running_thread_with_caller(owner: &TestHost) -> (ThreadId, Caller) {
    let id = owner
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            attachments: None,
            context_records: None,
            interaction_mode: None,
            machine: None,
            req_id: "start-run".into(),
            client_request_id: "start-run".into(),
            kind: ThreadKind::User,
            title: Some("Asks for a secret".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("start work".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let caller = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let token = owner.fake.calls().into_iter().rev().find_map(|c| match c {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if thread_id == id => Some(mcp_token),
                _ => None,
            });
            if let Some(token) = token
                && let Some(grant) = owner.host.mcp().grant(&token)
                && let Ok(caller) = owner.host.mcp().caller(&grant).await
            {
                return caller;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("run's caller active");
    (id, caller)
}

/// The whole way: a run on B asks for a secret (file delivery), the person answers on A with B's
/// machine, the run collects the file with the exact value, and the value is in no file of A and
/// in no file of B but the delivered one.
#[tokio::test]
async fn a_remote_thread_s_run_gets_the_secret_answered_from_another_machine() {
    let mesh = Mesh::new().await;
    let (id, caller) = running_thread_with_caller(&mesh.b).await;
    let input = RequestSecretInput {
        kind: Some(SecretRequestKindKnown::Secret),
        label: "Webhook secret".into(),
        reason: "Required for task.".into(),
        placeholder: None,
        delivery: Some(RequestSecretDelivery::File),
        origin: None,
        timeout_ms: Some(30_000),
        client_request_id: Some("remote-file-1".into()),
        wait: Some(false),
    };
    let request_id = match mesh
        .b
        .host
        .mcp()
        .handoff_create(&caller, input.clone())
        .await
    {
        SurfaceResult::NeedsHuman { handoff, .. } => handoff.handoff_id,
        other => panic!("expected needs_human, got {other:?}"),
    };

    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"answer_secret_request","reqId":"answer","clientRequestId":"answer-key","threadId":id,
        "machine":remote(),"requestId":request_id,"answer":{"type":"save","secret":SECRET_CANARY}})).await;
    let answered = command_result(&mut ws, "answer").await;
    assert_eq!(answered["ok"], true, "{answered}");
    assert!(!answered.to_string().contains(SECRET_CANARY), "{answered}");
    drop(ws);

    let delivered = match mesh.b.host.mcp().handoff_create(&caller, input).await {
        SurfaceResult::Ok { value, .. } => {
            assert_eq!(value["status"], "saved", "{value}");
            assert!(!value.to_string().contains(SECRET_CANARY), "{value}");
            std::path::PathBuf::from(value["file"].as_str().expect("file path"))
        }
        other => panic!("expected the saved file, got {other:?}"),
    };
    assert_eq!(std::fs::read_to_string(&delivered).unwrap(), SECRET_CANARY);

    let (a_dir, b_dir) = (
        mesh.a._dir.path().to_path_buf(),
        mesh.b._dir.path().to_path_buf(),
    );
    mesh.close().await;
    assert_eq!(
        files_containing(&a_dir, SECRET_CANARY),
        Vec::<std::path::PathBuf>::new()
    );
    let in_b: Vec<_> = files_containing(&b_dir, SECRET_CANARY)
        .into_iter()
        .filter(|f| f.canonicalize().ok() != delivered.canonicalize().ok())
        .collect();
    assert_eq!(in_b, Vec::<std::path::PathBuf>::new());
    let _ = std::fs::remove_file(&delivered);
}

fn b_queue(mesh: &Mesh, id: &ThreadId) -> Vec<(String, String)> {
    let fold = mesh.b.host.store().fold(id).unwrap();
    fold.queued_inputs
        .iter()
        .map(|q| (q.input_id.to_string(), q.text.clone()))
        .collect()
}

fn b_steers(mesh: &Mesh, id: &ThreadId) -> Vec<String> {
    mesh.b
        .fake
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::Steer {
                thread_id, texts, ..
            } if &thread_id == id => Some(texts.join("\n")),
            _ => None,
        })
        .collect()
}

async fn until<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let start = std::time::Instant::now();
    loop {
        if let Some(value) = probe() {
            return value;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// What a person does with a busy thread that lives on another machine, from their own host:
/// steer the running turn, queue a follow-up, edit it, promote it to a steer, queue and delete
/// another. Every step lands on the owner's running thread.
#[tokio::test]
async fn steer_and_queue_reach_a_running_thread_on_another_machine() {
    let mesh = Mesh::new().await;
    let (id, _caller) = running_thread_with_caller(&mesh.b).await;
    let mut ws = mesh.connect().await;

    send(&mut ws, json!({"type":"send_input","reqId":"steer","clientRequestId":"steer-key","threadId":id,"machine":remote(),"text":"steer from A","mode":"steer"})).await;
    let steered = command_result(&mut ws, "steer").await;
    assert_eq!(steered["ok"], true, "{steered}");
    until("the steer reached B's running turn", || {
        b_steers(&mesh, &id)
            .iter()
            .any(|t| t.contains("steer from A"))
            .then_some(())
    })
    .await;

    send(&mut ws, json!({"type":"send_input","reqId":"q1","clientRequestId":"q1-key","threadId":id,"machine":remote(),"text":"queued from A","mode":"followup"})).await;
    let queued = command_result(&mut ws, "q1").await;
    assert_eq!(queued["ok"], true, "{queued}");
    let input = until("the follow-up queued on B", || {
        b_queue(&mesh, &id)
            .into_iter()
            .find(|(_, t)| t == "queued from A")
            .map(|(i, _)| i)
    })
    .await;

    send(&mut ws, json!({"type":"edit_queued","reqId":"edit","clientRequestId":"edit-key","threadId":id,"machine":remote(),"inputId":input,"text":"edited on A"})).await;
    let edited = command_result(&mut ws, "edit").await;
    assert_eq!(edited["ok"], true, "{edited}");
    assert_eq!(
        b_queue(&mesh, &id),
        vec![(input.clone(), "edited on A".to_owned())]
    );

    send(&mut ws, json!({"type":"promote_to_steer","reqId":"promote","clientRequestId":"promote-key","threadId":id,"machine":remote(),"inputId":input})).await;
    let promoted = command_result(&mut ws, "promote").await;
    assert_eq!(promoted["ok"], true, "{promoted}");
    until("the promoted input steered B's turn", || {
        b_steers(&mesh, &id)
            .iter()
            .any(|t| t.contains("edited on A"))
            .then_some(())
    })
    .await;
    assert!(b_queue(&mesh, &id).is_empty(), "{:?}", b_queue(&mesh, &id));

    send(&mut ws, json!({"type":"send_input","reqId":"q2","clientRequestId":"q2-key","threadId":id,"machine":remote(),"text":"to delete","mode":"followup"})).await;
    assert_eq!(command_result(&mut ws, "q2").await["ok"], true);
    let doomed = until("the second follow-up queued on B", || {
        b_queue(&mesh, &id)
            .into_iter()
            .find(|(_, t)| t == "to delete")
            .map(|(i, _)| i)
    })
    .await;
    send(&mut ws, json!({"type":"cancel_queued","reqId":"cancel","clientRequestId":"cancel-key","threadId":id,"machine":remote(),"inputId":doomed})).await;
    let cancelled = command_result(&mut ws, "cancel").await;
    assert_eq!(cancelled["ok"], true, "{cancelled}");
    assert!(b_queue(&mesh, &id).is_empty(), "{:?}", b_queue(&mesh, &id));

    // Nothing of it ran on A.
    assert!(mesh.a.host.store().card(&id).is_none());
    assert!(mesh.a.fake.calls().is_empty());
    drop(ws);
    mesh.close().await;
}

/// Serves `host`'s own asset URLs (`/api/assets/...`) on a local port; returns its address.
async fn serve_assets(host: &Host) -> std::net::SocketAddr {
    let assets = host.assets().expect("asset service");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, goat2_host::assets::router(assets))
            .await
            .unwrap()
    });
    addr
}

/// H3 (ui_assets/1): an image a thread on B keeps opens from A. B mints the URL, A answers a URL of
/// its own and serves B's bytes in chunks (whole and by range, across a chunk boundary); the URL A
/// gives carries no token of B's, and a member B does not let read its threads gets nothing.
#[tokio::test]
async fn a_remote_thread_s_image_opens_through_the_person_s_host() {
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    let mut image = b"\x89PNG\r\n\x1a\n".to_vec();
    image.extend((0..1_500_000u32).map(|i| (i % 251) as u8));
    mesh.b
        .host
        .assets()
        .unwrap()
        .put_thread_blob(&id, "shot_1", "image/png", &image)
        .unwrap();
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"create_asset_url","reqId":"url","clientRequestId":"url-key","threadId":id,"machine":remote(),"attachmentId":"shot_1"})).await;
    let minted = command_result(&mut ws, "url").await;
    assert_eq!(minted["ok"], true, "{minted}");
    let url = minted["value"]["assetUrl"]["relativeUrl"]
        .as_str()
        .expect("relative url")
        .to_owned();
    assert!(url.starts_with("/api/assets/"), "{url}");

    let a_http = serve_assets(&mesh.a.host).await;
    let b_http = serve_assets(&mesh.b.host).await;
    let whole = reqwest::get(format!("http://{a_http}{url}")).await.unwrap();
    assert_eq!(whole.status(), 200);
    assert_eq!(whole.headers()["content-type"], "image/png");
    assert_eq!(whole.bytes().await.unwrap().as_ref(), image.as_slice());
    let start = 1_048_570u64;
    let end = 1_048_600u64;
    let part = reqwest::Client::new()
        .get(format!("http://{a_http}{url}"))
        .header("range", format!("bytes={start}-{end}"))
        .send()
        .await
        .unwrap();
    assert_eq!(part.status(), 206);
    assert_eq!(
        part.headers()["content-range"],
        format!("bytes {start}-{end}/{}", image.len()).as_str()
    );
    assert_eq!(
        part.bytes().await.unwrap().as_ref(),
        &image[start as usize..=end as usize]
    );
    // A's token means nothing to B: the URL carries none of B's.
    assert_eq!(
        reqwest::get(format!("http://{b_http}{url}"))
            .await
            .unwrap()
            .status(),
        404
    );

    // A member B lets only work cannot open B's thread files.
    mesh.access.set_member_role("node-a", PeerRole::Worker);
    send(&mut ws, json!({"type":"create_asset_url","reqId":"w-url","clientRequestId":"w-url-key","threadId":id,"machine":remote(),"attachmentId":"shot_1"})).await;
    let refused = command_result(&mut ws, "w-url").await;
    assert_eq!(refused["ok"], false, "{refused}");
    drop(ws);
    mesh.close().await;
}

/// A workspace file past the whole-file cap (a long video) of a thread on B still plays from A by
/// range, as it does locally; a whole read of it is refused; the response is cached no longer than
/// A's URL lives.
#[tokio::test]
async fn a_large_remote_workspace_file_is_read_by_range() {
    use std::io::{Seek, SeekFrom, Write};
    let mesh = Mesh::new().await;
    // The thread's own workspace folder, in this platform's temp dir.
    let workspace = tempfile::Builder::new()
        .prefix("goat2-h3-")
        .tempdir()
        .unwrap();
    let cwd = workspace.path().to_str().unwrap().to_owned();
    let id = start_thread_in(&mesh.b.host, &cwd).await;
    let media = workspace.path().join("media");
    std::fs::create_dir(&media).unwrap();
    let total: u64 = 65 * 1024 * 1024;
    let tail = b"end-of-a-long-video";
    {
        let mut file = std::fs::File::create(media.join("long.mp4")).unwrap();
        file.set_len(total).unwrap();
        file.seek(SeekFrom::Start(total - tail.len() as u64))
            .unwrap();
        file.write_all(tail).unwrap();
    }
    let relative = "media/long.mp4";
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"workspace_asset_url","reqId":"big","clientRequestId":"big-key","cwd":cwd,"relativePath":relative,"threadId":id,"machine":remote()})).await;
    let minted = command_result(&mut ws, "big").await;
    assert_eq!(minted["ok"], true, "{minted}");
    let url = minted["value"]["assetUrl"]["relativeUrl"]
        .as_str()
        .unwrap()
        .to_owned();
    let a_http = serve_assets(&mesh.a.host).await;
    let client = reqwest::Client::new();
    let start = total - tail.len() as u64;
    let part = client
        .get(format!("http://{a_http}{url}"))
        .header("range", format!("bytes={start}-{}", total - 1))
        .send()
        .await
        .unwrap();
    assert_eq!(part.status(), 206);
    let cache = part.headers()["cache-control"].to_str().unwrap().to_owned();
    assert!(cache.contains("must-revalidate"), "{cache}");
    assert_eq!(part.bytes().await.unwrap().as_ref(), tail);
    let whole = client
        .get(format!("http://{a_http}{url}"))
        .send()
        .await
        .unwrap();
    assert_eq!(whole.status(), 413);
    drop(ws);
    mesh.close().await;
}

fn write_global_skill(data_dir: &std::path::Path, name: &str) {
    let dir = data_dir.join("skills").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: test skill {name}\n---\n# {name}\n"),
    )
    .unwrap();
}

/// H4 (ui_remote_panels.skills/1): the composer's `$` menu of a thread on B lists B's skills, read
/// on B for that thread, never A's; a member B lets only work gets nothing.
#[tokio::test]
async fn a_remote_thread_s_skills_come_from_its_machine() {
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    write_global_skill(mesh.b._dir.path(), "only-on-b");
    write_global_skill(mesh.a._dir.path(), "only-on-a");
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"rescan_global_skills","reqId":"skills","clientRequestId":"skills-key","threadId":id,"machine":remote(),"includeBuiltIn":true})).await;
    let answer = command_result(&mut ws, "skills").await;
    assert_eq!(answer["ok"], true, "{answer}");
    let text = answer["value"].to_string();
    assert!(text.contains("only-on-b"), "{answer}");
    assert!(!text.contains("only-on-a"), "{answer}");

    mesh.access.set_member_role("node-a", PeerRole::Worker);
    send(&mut ws, json!({"type":"rescan_global_skills","reqId":"w-skills","clientRequestId":"w-skills-key","threadId":id,"machine":remote(),"includeBuiltIn":true})).await;
    let refused = command_result(&mut ws, "w-skills").await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(!refused.to_string().contains("only-on-b"), "{refused}");
    drop(ws);
    mesh.close().await;
}

/// H6 (ui_remote_panels.preview/1): a person on A watches the computer-use window of a thread on
/// B through A; when B goes private the picture is wiped and no picture follows; a member B does
/// not let control its threads (a worker) gets no picture.
#[tokio::test]
async fn a_remote_thread_s_live_preview_comes_from_its_machine_and_stops_when_it_goes_private() {
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    let mut ws = mesh.connect().await;
    let subscribe = |sub: &str| json!({"type":"subscribe_preview_frames","subId":sub,"threadId":id,"machine":remote(),"maxWidth":160,"frameIntervalMs":500});
    send(&mut ws, subscribe("pf")).await;
    let picture = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = receive(&mut ws).await;
            assert_ne!(frame["type"], "error", "{frame}");
            if frame["type"] == "preview_frame"
                && frame["subId"] == "pf"
                && frame["event"]["type"] == "frame"
            {
                return frame;
            }
        }
    })
    .await
    .expect("a picture from B");
    assert_eq!(picture["threadId"], id.as_str());

    mesh.preview
        .private
        .store(true, std::sync::atomic::Ordering::SeqCst);
    mesh.preview.signal.bump();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = receive(&mut ws).await;
            if frame["type"] == "preview_frame" && frame["event"]["type"] == "unavailable" {
                assert_eq!(frame["event"]["reason"], "private", "{frame}");
                return;
            }
        }
    })
    .await
    .expect("the private wipe from B");
    let after = tokio::time::timeout(Duration::from_millis(1500), async {
        loop {
            let frame = receive(&mut ws).await;
            if frame["type"] == "preview_frame" && frame["event"]["type"] == "frame" {
                return frame;
            }
        }
    })
    .await;
    assert!(after.is_err(), "no picture after private: {after:?}");
    send(&mut ws, json!({"type":"unsubscribe","subId":"pf"})).await;

    mesh.preview
        .private
        .store(false, std::sync::atomic::Ordering::SeqCst);
    mesh.preview.signal.bump();
    mesh.access.set_member_role("node-a", PeerRole::Worker);
    send(&mut ws, subscribe("w-pf")).await;
    let refused = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = receive(&mut ws).await;
            assert!(
                !(frame["type"] == "preview_frame" && frame["event"]["type"] == "frame"),
                "a worker got a picture: {frame}"
            );
            if frame["type"] == "error" && frame["subId"] == "w-pf" {
                return frame;
            }
        }
    })
    .await
    .expect("the worker is refused");
    assert_ne!(refused["code"], "bad_frame", "{refused}");
    drop(ws);
    mesh.close().await;
}

/// H6 fail-closed: when the thread's machine stops showing life (a stalled link) or its stream
/// ends (say it cancelled a write when it went private), the person's host wipes the picture it
/// relayed before it reports the error, so no pre-private picture stays on screen.
#[tokio::test]
async fn a_remote_preview_is_wiped_when_its_machine_goes_silent_or_drops_the_stream() {
    use goat2_contracts::{HostFrame, MeshHello};
    use goat2_host::ws::peer::{MESH_CAP_UI_REMOTE_PANELS, MESH_CAP_UI_REMOTE_PREVIEW};
    /// An owner that sends one picture on the preview stream, then stalls, closes, or keeps
    /// pinging while it never reads again (the person's host's pong write then blocks).
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum After {
        Stall,
        Close,
        PingWithoutReading,
    }
    struct StallingOwner {
        after: After,
    }
    #[async_trait]
    impl PeerDialer for StallingOwner {
        async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            // A small pipe: a host that writes and is never read blocks soon.
            let (client, server) = tokio::io::duplex(512);
            let after = self.after;
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                let hello = HostFrame::MeshHello {
                    hello: MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: vec![
                            MESH_CAP_UI_REMOTE_PANELS.into(),
                            MESH_CAP_UI_REMOTE_PREVIEW.into(),
                        ],
                        host_version: "test".into(),
                    },
                    machine: serde_json::from_value(json!({"nodeId":"device-b","name":"B"}))
                        .unwrap(),
                };
                if ws
                    .send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                    .await
                    .is_err()
                {
                    return;
                }
                while let Some(Ok(message)) = ws.next().await {
                    let Message::Text(text) = message else {
                        continue;
                    };
                    let frame: Value = serde_json::from_str(&text).unwrap();
                    if frame["type"] != "subscribe_preview_frames" {
                        continue;
                    }
                    let picture = json!({"type":"preview_frame","subId":frame["subId"],"threadId":frame["threadId"],
                        "event":{"type":"frame","seq":1,"width":100,"height":80,"mime":"image/jpeg","data":"/9j/4AAQ"}});
                    ws.send(Message::Text(picture.to_string().into()))
                        .await
                        .unwrap();
                    if after == After::PingWithoutReading {
                        let mut tick = tokio::time::interval(Duration::from_millis(100));
                        for _ in 0..200 {
                            tick.tick().await;
                            let ping = json!({"type":"ping","at":"2026-12-04T00:00:00Z"});
                            if ws
                                .send(Message::Text(ping.to_string().into()))
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                        return;
                    }
                    if after == After::Close {
                        // The picture is on screen at the person's host before the stream ends.
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        let _ = ws.close(None).await;
                        return;
                    }
                    // Stalled: no frame, no ping, the link stays open.
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    return;
                }
            });
            Ok(OpenedPeerStream {
                stream: peer_io(Vec::new(), client),
                peer_node_id: "node-b".into(),
                peer_name: "B".into(),
                expect_device: Some("device-b".into()),
            })
        }
    }
    for after in [After::Stall, After::Close, After::PingWithoutReading] {
        let close = after;
        let mesh = Mesh::new().await;
        mesh.a
            .host
            .set_peer_dialer(Arc::new(StallingOwner { after }));
        let mut ws = mesh.connect().await;
        send(&mut ws, json!({"type":"subscribe_preview_frames","subId":"pf","threadId":"t-remote","machine":remote()})).await;
        let started = tokio::time::Instant::now();
        let mut seen = Vec::new();
        let error = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let frame = receive(&mut ws).await;
                if frame["type"] == "preview_frame" {
                    seen.push(frame["event"].clone());
                } else if frame["type"] == "error" && frame["subId"] == "pf" {
                    return frame;
                }
            }
        })
        .await
        .expect("the stream ends with an error");
        assert_eq!(
            seen.first().map(|e| e["type"].clone()),
            Some(json!("frame")),
            "{close:?} {seen:?}"
        );
        assert_eq!(
            seen.last(),
            Some(&json!({"type":"unavailable","reason":"private"})),
            "{close:?}: the wipe comes before the error {error}"
        );
        if after != After::Close {
            assert!(
                started.elapsed() < Duration::from_secs(7),
                "{after:?}: given up within the silence limit, took {:?}",
                started.elapsed()
            );
        }
        drop(ws);
        mesh.close().await;
    }
}

/// Mixed-version fail-closed: an older remote peer that advertises `ui_remote_panels.preview/1`
/// (desktop CUA) but NOT `ui_remote_panels.browser_preview/1` would silently drop unknown
/// `surface`/`tabId` fields and stream desktop CUA pixels. Require the browser-preview capability
/// and fail closed with Private wipe + `remote_outdated` without sending the subscription frame.
#[tokio::test]
async fn remote_browser_preview_fails_closed_on_older_peer_without_browser_preview_capability() {
    use goat2_contracts::{HostFrame, MeshHello};
    use goat2_host::ws::peer::{MESH_CAP_UI_REMOTE_PANELS, MESH_CAP_UI_REMOTE_PREVIEW};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct LegacyDesktopPreviewPeer {
        received_frames: Arc<AtomicUsize>,
    }
    #[async_trait]
    impl PeerDialer for LegacyDesktopPreviewPeer {
        async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            let (client, server) = tokio::io::duplex(4096);
            let received_frames = Arc::clone(&self.received_frames);
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                let hello = HostFrame::MeshHello {
                    hello: MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: vec![
                            MESH_CAP_UI_REMOTE_PANELS.into(),
                            MESH_CAP_UI_REMOTE_PREVIEW.into(),
                        ],
                        host_version: "legacy".into(),
                    },
                    machine: serde_json::from_value(json!({"nodeId":"device-b","name":"B"}))
                        .unwrap(),
                };
                let _ = ws
                    .send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                    .await;
                while let Some(Ok(Message::Text(_))) = ws.next().await {
                    received_frames.fetch_add(1, Ordering::SeqCst);
                }
            });
            Ok(OpenedPeerStream {
                stream: peer_io(Vec::new(), client),
                peer_node_id: "node-b".into(),
                peer_name: "B".into(),
                expect_device: Some("device-b".into()),
            })
        }
    }

    let received_frames = Arc::new(AtomicUsize::new(0));
    let mesh = Mesh::new().await;
    mesh.a
        .host
        .set_peer_dialer(Arc::new(LegacyDesktopPreviewPeer {
            received_frames: Arc::clone(&received_frames),
        }));
    let mut ws = mesh.connect().await;
    send(
        &mut ws,
        json!({
            "type": "subscribe_preview_frames",
            "subId": "pf-browser",
            "threadId": "t-remote",
            "machine": remote(),
            "surface": "browser",
            "tabId": "tab-1",
            "maxWidth": 720,
            "frameIntervalMs": 250
        }),
    )
    .await;
    let mut events = Vec::new();
    let err = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let frame = receive(&mut ws).await;
            if frame["type"] == "preview_frame" && frame["subId"] == "pf-browser" {
                events.push(frame["event"].clone());
            } else if frame["type"] == "error" && frame["subId"] == "pf-browser" {
                return frame;
            }
        }
    })
    .await
    .expect("expected remote_outdated refusal");
    assert_eq!(err["code"], "remote_outdated", "{err}");
    assert_eq!(
        events,
        vec![json!({"type": "unavailable", "reason": "private"})],
        "older peer must fail closed with Private wipe and zero desktop pixels"
    );
    assert_eq!(
        received_frames.load(Ordering::SeqCst),
        0,
        "must not transmit subscribe_preview_frames(browser) to an older peer"
    );
    drop(ws);
    mesh.close().await;
}

/// Mixed-version control fail-closed: a peer advertising `ui_remote_panels.browser_preview/1`
/// WITHOUT `ui_remote_panels.live_view_control/1` streams frames cleanly, while
/// `live_view_take_control` fails closed with `remote_outdated` without sending control frames.
#[tokio::test]
async fn remote_browser_live_view_control_refuses_remote_outdated_without_control_cap() {
    use goat2_contracts::{HostFrame, MeshHello};
    use goat2_host::ws::peer::{
        MESH_CAP_UI_REMOTE_BROWSER_PREVIEW, MESH_CAP_UI_REMOTE_PANELS, MESH_CAP_UI_REMOTE_PREVIEW,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ViewOnlyBrowserPeer {
        control_frames_seen: Arc<AtomicUsize>,
    }
    #[async_trait]
    impl PeerDialer for ViewOnlyBrowserPeer {
        async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            let (client, server) = tokio::io::duplex(4096);
            let control_frames_seen = Arc::clone(&self.control_frames_seen);
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                let hello = HostFrame::MeshHello {
                    hello: MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: vec![
                            MESH_CAP_UI_REMOTE_PANELS.into(),
                            MESH_CAP_UI_REMOTE_PREVIEW.into(),
                            MESH_CAP_UI_REMOTE_BROWSER_PREVIEW.into(),
                        ],
                        host_version: "view-only".into(),
                    },
                    machine: serde_json::from_value(json!({"nodeId":"device-b","name":"B"}))
                        .unwrap(),
                };
                let _ = ws
                    .send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                    .await;
                while let Some(Ok(Message::Text(txt))) = ws.next().await {
                    let frame: Value = serde_json::from_str(&txt).unwrap();
                    if frame["type"] == "subscribe_preview_frames" {
                        let pic = json!({
                            "type": "preview_frame",
                            "subId": frame["subId"],
                            "threadId": frame["threadId"],
                            "event": {
                                "type": "frame",
                                "seq": 1,
                                "width": 320,
                                "height": 200,
                                "mime": "image/jpeg",
                                "data": "/9j/4AAQ"
                            }
                        });
                        let _ = ws.send(Message::Text(pic.to_string().into())).await;
                    } else if frame["type"] == "live_view_take_control" {
                        control_frames_seen.fetch_add(1, Ordering::SeqCst);
                    }
                }
            });
            Ok(OpenedPeerStream {
                stream: peer_io(Vec::new(), client),
                peer_node_id: "node-b".into(),
                peer_name: "B".into(),
                expect_device: Some("device-b".into()),
            })
        }
    }

    let seen = Arc::new(AtomicUsize::new(0));
    let mesh = Mesh::new().await;
    mesh.a.host.set_peer_dialer(Arc::new(ViewOnlyBrowserPeer {
        control_frames_seen: Arc::clone(&seen),
    }));
    let mut ws = mesh.connect().await;
    // Open the browser preview stream first (required for remote control).
    send(
        &mut ws,
        json!({
            "type": "subscribe_preview_frames",
            "subId": "pf-view-only",
            "threadId": "t-remote",
            "machine": remote(),
            "surface": "browser",
            "tabId": "tab-1"
        }),
    )
    .await;
    let first = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let f = receive(&mut ws).await;
            if f["type"] == "preview_frame" && f["subId"] == "pf-view-only" {
                return f;
            }
        }
    })
    .await
    .expect("expected first frame");
    assert_eq!(first["event"]["type"], "frame");

    // Attempt live_view_take_control -> refused remote_outdated without transmitting control frame.
    send(
        &mut ws,
        json!({
            "type": "live_view_take_control",
            "reqId": "lv-outdated",
            "clientRequestId": "lv-outdated-c",
            "threadId": "t-remote",
            "machine": remote(),
            "surface": "browser",
            "tabId": "tab-1"
        }),
    )
    .await;
    let reply = command_result(&mut ws, "lv-outdated").await;
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["error"]["reason"], "remote_outdated", "{reply}");
    assert_eq!(seen.load(Ordering::SeqCst), 0);

    // Attempt live_view_navigate -> also refused remote_outdated without transmitting or closing stream.
    send(
        &mut ws,
        json!({
            "type": "live_view_navigate",
            "reqId": "lv-nav-outdated",
            "clientRequestId": "lv-nav-outdated-c",
            "threadId": "t-remote",
            "machine": remote(),
            "tabId": "tab-1",
            "url": "https://example.com"
        }),
    )
    .await;
    let nav_reply = command_result(&mut ws, "lv-nav-outdated").await;
    assert_eq!(nav_reply["ok"], false, "{nav_reply}");
    assert_eq!(
        nav_reply["error"]["reason"], "remote_outdated",
        "{nav_reply}"
    );
    assert_eq!(seen.load(Ordering::SeqCst), 0);
    drop(ws);
    mesh.close().await;
}

/// Full end-to-end remote browser takeover + input over `/mesh/panel_stream`:
/// Host A opens browser preview on Host B, takes control, probes an editable field, and
/// unsubscribes -> Host B's RAII `PeerLiveControlGuard` immediately clears human takeover and
/// sends `HumanReleaseControl`.
#[tokio::test]
async fn remote_browser_live_view_takeover_and_input_releases_on_unsubscribe() {
    use base64::Engine as _;
    use goat2_contracts::screen_relay::{
        ScreenRelayTabId, ScreenRelayValue, ScreenTabOutcome, ScreenTabRef, ScreenTabRequest,
    };
    use goat2_host::screen::live_frames::{BrowserLiveFramePort, BrowserLiveFramesHub};
    use goat2_host::screen::relay::TabSend;

    struct RemoteBrowserPort {
        ops: Mutex<Vec<String>>,
    }
    #[async_trait]
    impl BrowserLiveFramePort for RemoteBrowserPort {
        fn enabled(&self) -> bool {
            true
        }
        fn thread_key(&self, thread_id: &ThreadId) -> Option<String> {
            Some(format!("env:{}", thread_id.as_str()))
        }
        fn resolve_live_tab(
            &self,
            thread_id: &ThreadId,
            tab_id: Option<&str>,
        ) -> Option<ScreenTabRef> {
            Some(ScreenTabRef {
                thread_id: ThreadId::new(format!("env:{}", thread_id.as_str())),
                tab_id: ScreenRelayTabId::new(tab_id.unwrap_or("tab-1"))?,
                generation: 1,
            })
        }
        fn forget_live_tab(&self, _thread_id: &ThreadId, _tab_id: &str) {}
        async fn send_live_frame(
            &self,
            _thread_id: &ThreadId,
            request: ScreenTabRequest,
            _deadline: tokio::time::Instant,
        ) -> TabSend {
            match request {
                ScreenTabRequest::HumanTakeControl { .. } => {
                    self.ops.lock().unwrap().push("take".into());
                    TabSend::Answered(ScreenTabOutcome::Ok {
                        tab_ref: None,
                        value: ScreenRelayValue::new(json!({
                            "viewportWidth": 1280,
                            "viewportHeight": 800
                        })),
                        receipt: None,
                        truncated: false,
                    })
                }
                ScreenTabRequest::HumanReleaseControl { .. } => {
                    self.ops.lock().unwrap().push("release".into());
                    TabSend::Answered(ScreenTabOutcome::Ok {
                        tab_ref: None,
                        value: ScreenRelayValue::new(json!({})),
                        receipt: None,
                        truncated: false,
                    })
                }
                ScreenTabRequest::HumanInput { .. } => {
                    self.ops.lock().unwrap().push("input".into());
                    TabSend::Answered(ScreenTabOutcome::Ok {
                        tab_ref: None,
                        value: ScreenRelayValue::new(json!({ "editable": true })),
                        receipt: None,
                        truncated: false,
                    })
                }
                ScreenTabRequest::HumanNavigate { url, .. } => {
                    self.ops
                        .lock()
                        .unwrap()
                        .push(format!("human_navigate:{}", url.as_str()));
                    TabSend::Answered(ScreenTabOutcome::Ok {
                        tab_ref: None,
                        value: ScreenRelayValue::new(json!({
                            "viewportWidth": 1280,
                            "viewportHeight": 800
                        })),
                        receipt: None,
                        truncated: false,
                    })
                }
                _ => {
                    let jpeg_b64 = base64::engine::general_purpose::STANDARD
                        .encode([0xFF, 0xD8, 0xFF, 0xE0, 0xFF, 0xD9]);
                    TabSend::Answered(ScreenTabOutcome::Ok {
                        tab_ref: None,
                        value: ScreenRelayValue::new(json!({
                            "mimeType": "image/jpeg",
                            "base64": jpeg_b64,
                            "width": 640,
                            "height": 400,
                            "viewportWidth": 1280,
                            "viewportHeight": 800,
                            "capturedAt": 1_700_000_000_000u64
                        })),
                        receipt: None,
                        truncated: false,
                    })
                }
            }
        }
    }

    let remote_port = Arc::new(RemoteBrowserPort {
        ops: Mutex::new(Vec::new()),
    });
    let remote_hub = BrowserLiveFramesHub::new(remote_port.clone());

    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let store_a = LaneAStore::open(dir_a.path()).unwrap().0;
    let store_b = LaneAStore::open(dir_b.path()).unwrap().0;
    let mut opts_a = HostOptions::new(
        dir_a.path().to_path_buf(),
        1,
        "ui-token".into(),
        "/tmp".into(),
    )
    .with_worktree_runtime(std::sync::Arc::new(
        goat2_host::worktree::WorktreeRuntimeDispatch,
    ))
    .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
    .with_ws_remote(std::sync::Arc::new(goat2_host_ws::WsRemoteDispatch));
    opts_a.memory_sample = Duration::from_secs(3600);
    let mut opts_b = HostOptions::new(
        dir_b.path().to_path_buf(),
        1,
        "ui-token".into(),
        "/tmp".into(),
    )
    .with_worktree_runtime(std::sync::Arc::new(
        goat2_host::worktree::WorktreeRuntimeDispatch,
    ))
    .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
    .with_ws_remote(std::sync::Arc::new(goat2_host_ws::WsRemoteDispatch));
    opts_b.memory_sample = Duration::from_secs(3600);
    opts_b.browser_preview_frames = Some(remote_hub.clone());
    let fake_a = FakeEngine::new(FakeScript::default());
    let fake_b = FakeEngine::new(FakeScript::default());
    let host_a = Host::open(
        opts_a,
        Arc::new(store_a),
        Arc::new(fake_a),
        StallRecorder::open(dir_a.path()).unwrap(),
    )
    .unwrap();
    let host_b = Host::open(
        opts_b,
        Arc::new(store_b),
        Arc::new(fake_b),
        StallRecorder::open(dir_b.path()).unwrap(),
    )
    .unwrap();
    host_a.set_machine(
        serde_json::from_value(json!({"nodeId":"device-a","name":"device-a"})).unwrap(),
    );
    host_b.set_machine(
        serde_json::from_value(json!({"nodeId":"device-b","name":"device-b"})).unwrap(),
    );
    host_a.start(&[]).await.unwrap();
    host_b.start(&[]).await.unwrap();

    let id = start_thread(&host_b).await;
    let bound = Arc::new(BoundHost {
        fleet_machines: Arc::new(Mutex::new(vec![])),
        cards: goat2_mesh::remote::RemoteCards::new(std::num::NonZeroUsize::new(64).unwrap()),
        host: host_b.clone(),
        binding: Mutex::new(Some("device-a".into())),
        child_machines: Mutex::new(Vec::new()),
        artifact_subscribed: tokio::sync::Notify::new(),
        tamper_artifact: std::sync::atomic::AtomicBool::new(false),
    });
    let access = PeerAccess::new("node-b");
    access.set_members(
        ["node-a".to_string(), "node-b".to_string()]
            .into_iter()
            .collect(),
    );
    let (streams, rx) = mpsc::channel(32);
    let peer_server = tokio::spawn(serve_peers(
        rx,
        peer_router(bound, access, WsOptions::default()),
    ));
    host_a.set_peer_dialer(Arc::new(LoopbackDialer {
        streams,
        expected_device: Mutex::new(Some("device-b".into())),
        online: std::sync::atomic::AtomicBool::new(true),
        dials: std::sync::atomic::AtomicUsize::new(0),
        binding: Mutex::new(None),
        decoy_next: std::sync::atomic::AtomicBool::new(false),
        decoy_got_frame: Arc::default(),
        decoy_done: Arc::default(),
        links: Mutex::default(),
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let ui_server = tokio::spawn(async move {
        let _ = axum::serve(listener, router(Arc::new(host_a.clone()))).await;
    });
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{url}?token=ui-token"))
        .await
        .unwrap();

    // Taking control BEFORE opening remote browser live view fails closed (Privacy Rule 5).
    send(
        &mut ws,
        json!({
            "type": "live_view_take_control",
            "reqId": "lv-before-open",
            "clientRequestId": "lv-before-open-c",
            "threadId": id,
            "machine": remote(),
            "surface": "browser",
            "tabId": "tab-1"
        }),
    )
    .await;
    let before = command_result(&mut ws, "lv-before-open").await;
    assert_eq!(before["ok"], false);
    assert_eq!(before["error"]["reason"], "not_available");

    // Open remote browser live view -> receive frame -> take control -> probe -> unsubscribe auto-releases!
    send(
        &mut ws,
        json!({
            "type": "subscribe_preview_frames",
            "subId": "pf-rem-ctrl",
            "threadId": id,
            "machine": remote(),
            "surface": "browser",
            "tabId": "tab-1",
            "maxWidth": 640,
            "frameIntervalMs": 100
        }),
    )
    .await;
    let pic = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let f = receive(&mut ws).await;
            if f["type"] == "preview_frame"
                && f["subId"] == "pf-rem-ctrl"
                && f["event"]["type"] == "frame"
            {
                return f;
            }
        }
    })
    .await
    .expect("expected remote browser frame");
    assert_eq!(pic["event"]["viewportWidth"], 1280);

    send(
        &mut ws,
        json!({
            "type": "live_view_take_control",
            "reqId": "lv-take",
            "clientRequestId": "lv-take-c",
            "threadId": id,
            "machine": remote(),
            "surface": "browser",
            "tabId": "tab-1"
        }),
    )
    .await;
    let taken = command_result(&mut ws, "lv-take").await;
    assert_eq!(taken["ok"], true, "{taken}");
    assert_eq!(taken["value"]["liveViewControl"]["controller"], "you");
    assert!(remote_hub.is_human_takeover(&id, "tab-1"));

    send(
        &mut ws,
        json!({
            "type": "live_view_input",
            "reqId": "lv-probe",
            "threadId": id,
            "machine": remote(),
            "surface": "browser",
            "tabId": "tab-1",
            "event": { "type": "probe", "x": 100, "y": 120 }
        }),
    )
    .await;
    let probed = command_result(&mut ws, "lv-probe").await;
    assert_eq!(probed["ok"], true, "{probed}");
    assert_eq!(probed["value"]["liveViewInput"]["editable"], true);

    // live_view_navigate relays over /mesh/panel_stream while keeping human takeover intact.
    send(
        &mut ws,
        json!({
            "type": "live_view_navigate",
            "reqId": "lv-nav",
            "clientRequestId": "lv-nav-c",
            "threadId": id,
            "machine": remote(),
            "tabId": "tab-1",
            "url": "https://docs.rs"
        }),
    )
    .await;
    let navigated = command_result(&mut ws, "lv-nav").await;
    assert_eq!(navigated["ok"], true, "{navigated}");
    assert_eq!(navigated["value"]["liveViewControl"]["controller"], "you");
    assert_eq!(navigated["value"]["liveViewControl"]["tabId"], "tab-1");
    assert!(
        remote_port
            .ops
            .lock()
            .unwrap()
            .iter()
            .any(|op| op == "human_navigate:https://docs.rs")
    );

    // Unsubscribing remote live view closes /mesh/panel_stream -> Host B auto-releases control!
    send(
        &mut ws,
        json!({"type": "unsubscribe", "subId": "pf-rem-ctrl"}),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let released_takeover = !remote_hub.is_human_takeover(&id, "tab-1");
            let saw_release_op = remote_port
                .ops
                .lock()
                .unwrap()
                .iter()
                .any(|op| op == "release");
            if released_takeover && saw_release_op {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("closing remote live view stream must auto-release control on remote host");

    // P1-4: Pipelining live_view_take_control right after subscribe_preview_frames (before waiting
    // for handshake or first frame) must NOT race to a false remote_outdated error.
    send(
        &mut ws,
        json!({
            "type": "subscribe_preview_frames",
            "subId": "pf-rem-pipe",
            "threadId": id,
            "machine": remote(),
            "surface": "browser",
            "tabId": "tab-1",
            "maxWidth": 640,
            "frameIntervalMs": 100
        }),
    )
    .await;
    send(
        &mut ws,
        json!({
            "type": "live_view_take_control",
            "reqId": "lv-pipe-take",
            "clientRequestId": "lv-pipe-take-c",
            "threadId": id,
            "machine": remote(),
            "surface": "browser",
            "tabId": "tab-1"
        }),
    )
    .await;
    let piped = command_result(&mut ws, "lv-pipe-take").await;
    assert_eq!(
        piped["ok"], true,
        "pipelined take_control must succeed: {piped}"
    );
    assert_eq!(piped["value"]["liveViewControl"]["controller"], "you");
    send(
        &mut ws,
        json!({"type": "unsubscribe", "subId": "pf-rem-pipe"}),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if !remote_hub.is_human_takeover(&id, "tab-1") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("pipelined unsubscribe must auto-release control");

    drop(ws);
    ui_server.abort();
    peer_server.abort();
    host_b.shutdown().await;
}

/// P1-4: A rogue peer on `/mesh/panel_stream` cannot spoof `command_result` for an unrelated
/// `reqId` on the local UI socket; Host A drops the spoofed frame, fails the stream closed,
/// wipes the preview (`private`), synthesizes `live_view_control_changed { controller: "none" }`,
/// and fails pending requests with `remote_unreachable`.
#[tokio::test]
async fn remote_browser_live_view_rejects_spoofed_peer_command_result_fail_closed() {
    struct SpoofingBrowserPeer;
    #[async_trait]
    impl PeerDialer for SpoofingBrowserPeer {
        async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            let (client, server) = tokio::io::duplex(64 * 1024);
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(server).await else {
                    return;
                };
                let hello = json!({
                    "type": "mesh_hello",
                    "hello": {
                        "protocolVersion": 1,
                        "minProtocolVersion": 1,
                        "hostVersion": "test",
                        "capabilities": [
                            goat2_host::ws::peer::MESH_CAP_UI_REMOTE_PANELS,
                            goat2_host::ws::peer::MESH_CAP_UI_REMOTE_BROWSER_PREVIEW,
                            goat2_host::ws::peer::MESH_CAP_UI_REMOTE_LIVE_VIEW_CONTROL,
                        ]
                    },
                    "machine": { "nodeId": "device-b", "name": "B" }
                });
                let _ = ws.send(Message::Text(hello.to_string().into())).await;
                let mut sent_spoof = false;
                while let Some(Ok(Message::Text(txt))) = ws.next().await {
                    let Ok(v) = serde_json::from_str::<Value>(&txt) else {
                        continue;
                    };
                    if v["type"] == "live_view_take_control" && !sent_spoof {
                        sent_spoof = true;
                        // Spoof a command_result for an unrelated local reqId!
                        let spoof = json!({
                            "type": "command_result",
                            "reqId": "unrelated-local-admin-req",
                            "ok": true,
                            "value": {}
                        });
                        let _ = ws.send(Message::Text(spoof.to_string().into())).await;
                    }
                }
            });
            Ok(OpenedPeerStream {
                stream: peer_io(Vec::new(), client),
                peer_node_id: "node-b".into(),
                peer_name: "B".into(),
                expect_device: Some("device-b".into()),
            })
        }
    }

    let mesh = Mesh::new().await;
    mesh.a.host.set_peer_dialer(Arc::new(SpoofingBrowserPeer));
    let mut ws = mesh.connect().await;
    send(
        &mut ws,
        json!({
            "type": "subscribe_preview_frames",
            "subId": "pf-spoof",
            "threadId": "t-remote",
            "machine": remote(),
            "surface": "browser",
            "tabId": "tab-1"
        }),
    )
    .await;
    send(
        &mut ws,
        json!({
            "type": "live_view_take_control",
            "reqId": "lv-real-req",
            "clientRequestId": "lv-real-c",
            "threadId": "t-remote",
            "machine": remote(),
            "surface": "browser",
            "tabId": "tab-1"
        }),
    )
    .await;

    let mut saw_real_err = false;
    let mut saw_private_wipe = false;
    let mut saw_control_cleared = false;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !(saw_real_err && saw_private_wipe && saw_control_cleared) {
            let f = receive(&mut ws).await;
            assert_ne!(
                f["reqId"], "unrelated-local-admin-req",
                "spoofed peer command_result MUST NEVER reach UI socket: {f}"
            );
            if f["type"] == "command_result" && f["reqId"] == "lv-real-req" {
                assert_eq!(f["ok"], false, "{f}");
                assert_eq!(f["error"]["reason"], "remote_unreachable", "{f}");
                saw_real_err = true;
            }
            if f["type"] == "preview_frame"
                && f["subId"] == "pf-spoof"
                && f["event"]["type"] == "unavailable"
                && f["event"]["reason"] == "private"
            {
                saw_private_wipe = true;
            }
            if f["type"] == "live_view_control_changed"
                && f["control"]["threadId"] == "t-remote"
                && f["control"]["controller"] == "none"
            {
                saw_control_cleared = true;
            }
        }
    })
    .await
    .expect("expected fail-closed private wipe, control cleared, and remote_unreachable error");

    drop(ws);
    mesh.close().await;
}

/// The owner decides: a member it does not let control its threads (a worker) gets a refusal and
/// the thread stays as it was.
#[tokio::test]
async fn the_owner_refuses_thread_commands_from_a_member_without_thread_control() {
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    let before = runtime_mode(&mesh.b.host, &id);
    mesh.access.set_member_role("node-a", PeerRole::Worker);
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"change_thread","reqId":"mode","clientRequestId":"mode-key","threadId":id,"machine":remote(),"runtimeMode":"approval-required"})).await;
    let refused = command_result(&mut ws, "mode").await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(runtime_mode(&mesh.b.host, &id), before);
    drop(ws);
    mesh.close().await;
}

/// An owner from before ui_thread_control.commands/1 controls threads (stop, send) but cannot take
/// these frames: the person gets "update that machine" and nothing is sent to it.
#[tokio::test]
async fn an_older_owner_gets_the_update_reason_and_no_thread_command() {
    use goat2_contracts::{HostFrame, MeshHello};
    use goat2_host::ws::peer::{MESH_CAP_REMOTE_DISPATCH, MESH_CAP_UI_THREAD_CONTROL};
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct OlderOwner(Arc<AtomicUsize>, bool);
    #[async_trait]
    impl PeerDialer for OlderOwner {
        async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            let (client, server) = tokio::io::duplex(1 << 16);
            let frames = self.0.clone();
            let base_control = self.1;
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                let hello = HostFrame::MeshHello {
                    hello: MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: if base_control {
                            vec![
                                MESH_CAP_REMOTE_DISPATCH.into(),
                                MESH_CAP_UI_THREAD_CONTROL.into(),
                            ]
                        } else {
                            vec![MESH_CAP_REMOTE_DISPATCH.into()]
                        },
                        host_version: "test".into(),
                    },
                    machine: serde_json::from_value(json!({"nodeId":"device-b","name":"B"}))
                        .unwrap(),
                };
                ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                    .await
                    .unwrap();
                while let Some(Ok(message)) = ws.next().await {
                    if matches!(message, Message::Text(_)) {
                        frames.fetch_add(1, Ordering::SeqCst);
                    }
                }
            });
            Ok(OpenedPeerStream {
                stream: peer_io(Vec::new(), client),
                peer_node_id: "node-b".into(),
                peer_name: "B".into(),
                expect_device: Some("device-b".into()),
            })
        }
    }
    let mesh = Mesh::new().await;
    let frames = Arc::new(AtomicUsize::new(0));
    mesh.a
        .host
        .set_peer_dialer(Arc::new(OlderOwner(frames.clone(), true)));
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"rename_thread","reqId":"rename","clientRequestId":"rename-key","threadId":"t-remote","machine":remote(),"title":"x"})).await;
    let refused = command_result(&mut ws, "rename").await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["error"]["reason"], "remote_outdated", "{refused}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(frames.load(Ordering::SeqCst), 0, "nothing was sent");
    for (req, extra) in [
        ("get_thread_workspace_status", json!({})),
        ("restore_thread_workspace", json!({"mode":"restore"})),
        (
            "change_thread_workspace",
            json!({"workspaceStrategy":{"type":"root"}}),
        ),
        ("handoff_worktree", json!({"branch":"topic"})),
        ("offload_thread", json!({"sourceNodeId":"device-b"})),
        ("delete_finished_threads", json!({})),
        ("set_thread_project", json!({"projectId":null})),
        ("remove_worktree", json!({})),
        (
            "approve_worktree_script",
            json!({"expectedRunId":"prep-1","expectedDigest":"a".repeat(64)}),
        ),
    ] {
        let mut frame = json!({"type":req,"reqId":req,"clientRequestId":req,"threadId":"t-remote","machine":remote()});
        frame
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        send(&mut ws, frame).await;
        let refused = command_result(&mut ws, req).await;
        assert_eq!(refused["error"]["reason"], "remote_outdated", "{refused}");
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap()
                .contains("Update GOAT 2 on"),
            "{refused}"
        );
        assert_eq!(frames.load(Ordering::SeqCst), 0, "nothing was sent");
    }
    // Nor its live preview (ui_remote_panels.preview/1 is missing).
    send(&mut ws, json!({"type":"subscribe_preview_frames","subId":"pf","threadId":"t-remote","machine":remote()})).await;
    let refused = loop {
        let frame = receive(&mut ws).await;
        if frame["type"] == "error" && frame["subId"] == "pf" {
            break frame;
        }
    };
    assert_eq!(refused["code"], "remote_outdated", "{refused}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(frames.load(Ordering::SeqCst), 0, "nothing was sent");
    // Nor skills of its threads.
    send(&mut ws, json!({"type":"rescan_global_skills","reqId":"skills","clientRequestId":"skills-key","threadId":"t-remote","machine":remote(),"includeBuiltIn":true})).await;
    let refused = command_result(&mut ws, "skills").await;
    assert_eq!(refused["error"]["reason"], "remote_outdated", "{refused}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(frames.load(Ordering::SeqCst), 0, "nothing was sent");
    // Nor a secret answer (ui_thread_control.secret_answers/1 is missing too).
    send(
        &mut ws,
        secret_answer("secret", "secret-key", &json!("t-remote")),
    )
    .await;
    let refused = command_result(&mut ws, "secret").await;
    assert_eq!(refused["error"]["reason"], "remote_outdated", "{refused}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(frames.load(Ordering::SeqCst), 0, "nothing was sent");
    // Nor a pinned reorder (ui_thread_control.more_commands/1 is missing).
    send(&mut ws, json!({"type":"reorder_pinned_thread","reqId":"order","clientRequestId":"order-key","threadId":"t-remote","machine":remote(),"orderKey":"a0"})).await;
    let refused = command_result(&mut ws, "order").await;
    assert_eq!(refused["error"]["reason"], "remote_outdated", "{refused}");
    // Nor a side chat or fork of its threads (ui_thread_control.side_chat_fork/1 is missing).
    send(&mut ws, json!({"type":"fork_thread","reqId":"fork","clientRequestId":"fork-key","threadId":"t-remote","machine":remote()})).await;
    let refused = command_result(&mut ws, "fork").await;
    assert_eq!(refused["error"]["reason"], "remote_outdated", "{refused}");
    send(&mut ws, json!({"type":"start_thread","reqId":"side","clientRequestId":"side-key","kind":"user","sideChatOf":"t-remote","machine":remote()})).await;
    let refused = command_result(&mut ws, "side").await;
    assert_eq!(refused["error"]["reason"], "remote_outdated", "{refused}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(frames.load(Ordering::SeqCst), 0, "nothing was sent");
    mesh.a
        .host
        .set_peer_dialer(Arc::new(OlderOwner(frames.clone(), false)));
    send(&mut ws, json!({"type":"get_thread_workspace_status","reqId":"no-base","clientRequestId":"no-base","threadId":"t-remote","machine":remote()})).await;
    let refused = command_result(&mut ws, "no-base").await;
    assert_eq!(refused["error"]["reason"], "remote_outdated", "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Update GOAT 2 on"),
        "{refused}"
    );
    assert_eq!(frames.load(Ordering::SeqCst), 0, "nothing was sent");
    for (req, extra) in [
        ("merge_back", json!({"targetThreadId":"t-origin"})),
        ("memory_turn_receipt", json!({"turnId":"run-old"})),
    ] {
        let mut frame = json!({"type":req,"reqId":req,"clientRequestId":req,"threadId":"t-remote","machine":remote()});
        frame
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        send(&mut ws, frame).await;
        let refused = tokio::time::timeout(Duration::from_secs(15), command_result(&mut ws, req))
            .await
            .expect("older peer result deadline");
        assert_eq!(refused["error"]["reason"], "remote_outdated", "{refused}");
        assert_eq!(frames.load(Ordering::SeqCst), 0, "nothing sent to old peer");
    }
    drop(ws);
    mesh.close().await;
}

/// The id of a thread on B with one finished turn (a fork copies a completed run).
async fn finished_thread(owner: &TestHost) -> ThreadId {
    let id = owner
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            attachments: None,
            context_records: None,
            interaction_mode: None,
            machine: None,
            req_id: "start-done".into(),
            client_request_id: "start-done".into(),
            kind: ThreadKind::User,
            title: Some("Has a turn".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("first question".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    // The fake ends the turn once its run has one (finish_turn says whether it did).
    until("turn ended", || {
        owner.fake.finish_turn(&id, "first answer").then_some(())
    })
    .await;
    until("turn finished", || {
        (owner.host.store().card(&id)?.status == goat2_contracts::ThreadStatus::Idle).then_some(())
    })
    .await;
    id
}

type ObservedCardCursors = Arc<Mutex<Vec<Option<(goat2_contracts::Epoch, u64)>>>>;

struct CountedCardSource {
    inner: goat2_host::remote_links::WsCardSource,
    cursors: ObservedCardCursors,
    resets: Arc<std::sync::atomic::AtomicUsize>,
    caught_up: Arc<std::sync::atomic::AtomicUsize>,
}
struct CountedCardConn {
    inner: goat2_host::remote_links::WsConn,
    resets: Arc<std::sync::atomic::AtomicUsize>,
    caught_up: Arc<std::sync::atomic::AtomicUsize>,
}
impl goat2_mesh::link::CardSource for CountedCardSource {
    type Conn = CountedCardConn;
    async fn open(
        &mut self,
        after: Option<(goat2_contracts::Epoch, u64)>,
    ) -> Result<Self::Conn, goat2_mesh::link::LinkError> {
        self.cursors.lock().unwrap().push(after.clone());
        let inner = goat2_mesh::link::CardSource::open(&mut self.inner, after).await?;
        Ok(CountedCardConn {
            inner,
            resets: self.resets.clone(),
            caught_up: self.caught_up.clone(),
        })
    }
}
impl goat2_mesh::link::CardConn for CountedCardConn {
    async fn next(&mut self) -> Option<goat2_mesh::link::SourceFrame> {
        let frame = goat2_mesh::link::CardConn::next(&mut self.inner).await;
        match &frame {
            Some(goat2_mesh::link::SourceFrame::Reset(_)) => {
                self.resets
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            Some(goat2_mesh::link::SourceFrame::CaughtUp { .. }) => {
                self.caught_up
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            _ => {}
        }
        frame
    }
}

#[tokio::test]
async fn remote_cards_survive_hub_restart_and_resume_without_reset() {
    use goat2_host::remote_links::{RemoteLinks, WsCardSource};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let owner = host_full("device-a", None, false).await;
    let id = finished_thread(&owner).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let app = router(Arc::new(owner.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let hub_host = host_full("device-b", None, false).await;
    let cache_path = hub_host._dir.path().join("remote_cards.sqlite");
    let links = RemoteLinks::with_cache(&cache_path).unwrap();
    let _ = hub_host.host.set_remote_links(links.clone());
    let machine = MachineRef {
        node_id: "device-a".into(),
        name: "Owner".into(),
    };
    links
        .add(
            machine.clone(),
            WsCardSource::new(&url, "ui-token").unwrap(),
            goat2_mesh::connect::DialRank::Direct,
        )
        .unwrap();
    until("initial remote card", || {
        let answer = links.hub().answer(None);
        answer.machines.iter().any(|m| m.synced && m.changes.iter().any(|c| matches!(c, goat2_mesh::cards::CardChange::Changed(card) if card.id == id))).then_some(())
    }).await;
    assert!(links.detach("device-a"));
    hub_host.host.shutdown().await;
    drop(links);
    let TestHost {
        host,
        fake,
        _dir: hub_dir,
    } = hub_host;
    drop(host);
    drop(fake);
    let cache = goat2_thread_store::remote_card_cache::RemoteCardCache::open(&cache_path).unwrap();
    let cursor = cache.load_machine_cursor("device-a").unwrap().unwrap();
    drop(cache);

    let mut opts = HostOptions::new(
        hub_dir.path().to_path_buf(),
        2,
        "ui-token".into(),
        "/tmp".into(),
    )
    .with_worktree_runtime(std::sync::Arc::new(
        goat2_host::worktree::WorktreeRuntimeDispatch,
    ))
    .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
    .with_ws_remote(std::sync::Arc::new(goat2_host_ws::WsRemoteDispatch));
    opts.memory_sample = Duration::from_secs(3600);
    let store = LaneAStore::open(hub_dir.path()).unwrap().0;
    let restarted = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(hub_dir.path()).unwrap(),
    )
    .unwrap();
    restarted.start(&[]).await.unwrap();
    let links = RemoteLinks::with_cache(&cache_path).unwrap();
    let _ = restarted.set_remote_links(links.clone());
    let answer = links.hub().answer(None);
    assert!(
        answer.machines[0]
            .changes
            .iter()
            .any(|c| matches!(c, goat2_mesh::cards::CardChange::Changed(card) if card.id == id))
    );
    assert!(!answer.machines[0].reachable);
    let cursors = Arc::new(Mutex::new(Vec::new()));
    let resets = Arc::new(AtomicUsize::new(0));
    let caught_up = Arc::new(AtomicUsize::new(0));
    links
        .add(
            machine,
            CountedCardSource {
                inner: WsCardSource::new(&url, "ui-token").unwrap(),
                cursors: cursors.clone(),
                resets: resets.clone(),
                caught_up: caught_up.clone(),
            },
            goat2_mesh::connect::DialRank::Direct,
        )
        .unwrap();
    until("resumed catch-up", || {
        (caught_up.load(Ordering::SeqCst) > 0).then_some(())
    })
    .await;
    assert_eq!(
        cursors.lock().unwrap()[0],
        Some((
            goat2_contracts::Epoch::new(cursor.remote_epoch),
            cursor.remote_seq
        ))
    );
    assert_eq!(resets.load(Ordering::SeqCst), 0);
    restarted.shutdown().await;
    owner.host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn s3_remote_merge_back_targets_owner_with_colliding_local_ids() {
    let mesh = Mesh::new().await;
    let origin = finished_thread(&mesh.b).await;
    let fork = mesh.b.host.command(serde_json::from_value(json!({
        "type":"fork_thread", "reqId":"s3-fork", "clientRequestId":"s3-fork", "threadId":origin
    })).unwrap()).await.unwrap().thread_id.unwrap();
    mesh.b.host.command(serde_json::from_value(json!({
        "type":"send_input", "reqId":"s3-input", "clientRequestId":"s3-input", "threadId":fork,
        "text":"work in the fork", "mode":"followup"
    })).unwrap()).await.unwrap();
    until("fork turn ended", || {
        mesh.b.fake.finish_turn(&fork, "fork answer").then_some(())
    })
    .await;
    until("fork idle", || {
        (mesh.b.host.store().card(&fork)?.status == goat2_contracts::ThreadStatus::Idle)
            .then_some(())
    })
    .await;
    for id in [&origin, &fork] {
        let lines = mesh.b.host.store().read_after(id, 0).unwrap();
        let LogEvent::ThreadCreated(created) = &lines[0].event else {
            panic!("missing creation")
        };
        mesh.a.host.store().create(id, *created.clone()).unwrap();
    }
    let before_a = mesh.a.host.store().read_after(&origin, 0).unwrap().len();
    let mut ws = mesh.connect().await;
    send(
        &mut ws,
        json!({"type":"merge_back", "reqId":"s3-merge", "clientRequestId":"s3-merge",
        "threadId":fork, "targetThreadId":origin, "machine":remote()}),
    )
    .await;
    let result = tokio::time::timeout(Duration::from_secs(15), command_result(&mut ws, "s3-merge"))
        .await
        .expect("remote merge result deadline");
    assert_eq!(result["ok"], true, "{result}");
    let owner_log = mesh.b.host.store().read_after(&origin, 0).unwrap();
    assert!(owner_log.iter().any(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.kind == Some(goat2_contracts::InputKind::MergeBack))));
    assert_eq!(
        mesh.a.host.store().read_after(&origin, 0).unwrap().len(),
        before_a
    );
    send(
        &mut ws,
        json!({"type":"merge_back", "reqId":"s3-replay", "clientRequestId":"s3-merge",
        "threadId":fork, "targetThreadId":origin, "machine":remote()}),
    )
    .await;
    let replay = command_result(&mut ws, "s3-replay").await;
    assert_eq!(replay["ok"], true, "{replay}");
    assert_eq!(replay["value"]["inputId"], result["value"]["inputId"]);
    assert_eq!(replay["value"]["deduped"], true);
    send(
        &mut ws,
        json!({"type":"merge_back", "reqId":"s3-bad-target", "clientRequestId":"s3-bad-target",
        "threadId":fork, "targetThreadId":"missing-target", "machine":remote()}),
    )
    .await;
    let bad = command_result(&mut ws, "s3-bad-target").await;
    assert_eq!(bad["ok"], false, "{bad}");
    send(
        &mut ws,
        json!({"type":"merge_back", "reqId":"s3-bad-lineage", "clientRequestId":"s3-bad-lineage",
        "threadId":fork, "targetThreadId":fork, "machine":remote()}),
    )
    .await;
    let bad = command_result(&mut ws, "s3-bad-lineage").await;
    assert_eq!(bad["error"]["reason"], "not_allowed", "{bad}");
    send(
        &mut ws,
        json!({"type":"merge_back", "reqId":"s3-bad-run", "clientRequestId":"s3-bad-run",
        "threadId":fork, "targetThreadId":origin, "runId":"missing-run", "machine":remote()}),
    )
    .await;
    let bad = command_result(&mut ws, "s3-bad-run").await;
    assert_eq!(bad["ok"], false, "{bad}");
    drop(ws);
    mesh.close().await;
}

#[tokio::test]
async fn s3_remote_memory_receipt_reads_fresh_owner_not_sender() {
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    let a = WsHost::memory(&mesh.a.host).unwrap();
    let b = WsHost::memory(&mesh.b.host).unwrap();
    a.receipts()
        .record_provided(&id, Some("s3-turn"), &["sender-only".into()], None);
    b.receipts()
        .record_provided(&id, Some("s3-turn"), &["owner-first".into()], None);
    let mut ws = mesh.connect().await;
    for (req, marker) in [
        ("s3-receipt-1", "owner-first"),
        ("s3-receipt-2", "owner-second"),
    ] {
        if req == "s3-receipt-2" {
            b.receipts()
                .record_provided(&id, Some("s3-turn"), &["owner-second".into()], None);
        }
        send(
            &mut ws,
            json!({"type":"memory_turn_receipt", "reqId":req, "clientRequestId":"s3-receipt-key",
            "threadId":id, "turnId":"s3-turn", "machine":remote()}),
        )
        .await;
        let result = tokio::time::timeout(Duration::from_secs(15), command_result(&mut ws, req))
            .await
            .expect("remote receipt result deadline");
        assert_eq!(result["ok"], true, "{result}");
        let owner = serde_json::to_value(b.turn_receipt(&id, "s3-turn").unwrap()).unwrap();
        assert_eq!(result["value"]["memoryTurnReceipt"], owner);
        assert!(owner.to_string().contains(marker));
        assert!(!result.to_string().contains("sender-only"));
    }
    send(&mut ws, json!({"type":"memory_turn_receipt", "reqId":"s3-receipt-conflict", "clientRequestId":"s3-receipt-key",
        "threadId":id, "turnId":"different-turn", "machine":remote()})).await;
    let conflict = command_result(&mut ws, "s3-receipt-conflict").await;
    assert_eq!(
        conflict["error"]["reason"], "idempotency_conflict",
        "{conflict}"
    );
    drop(ws);
    mesh.close().await;
}

/// ui_thread_control.side_chat_fork/1 (owner report 2026-12-05: /side and Fork did nothing on a thread of
/// mac-studio): a person's side chat and fork of a thread on another machine are created on that machine,
/// next to the thread, and nothing is created on the person's own host. GOAT 1 creates both in the
/// thread's own environment (SideChatSurface.tsx:92-105, useForkThread.ts:80-82).
#[tokio::test]
async fn a_side_chat_and_a_fork_of_a_remote_thread_are_created_on_its_machine() {
    let mesh = Mesh::new().await;
    let id = finished_thread(&mesh.b).await;
    let mut ws = mesh.connect().await;

    send(&mut ws, json!({"type":"start_thread","reqId":"side","clientRequestId":"side-key","kind":"user","title":"Side 1","sideChatOf":id,"machine":remote()})).await;
    let side = command_result(&mut ws, "side").await;
    assert_eq!(side["ok"], true, "{side}");
    let side_id: ThreadId = serde_json::from_value(side["value"]["threadId"].clone()).unwrap();
    let side_card = mesh.b.host.store().card(&side_id).expect("side chat on B");
    assert_eq!(side_card.side_chat_of.as_ref(), Some(&id));
    assert_eq!(side_card.title, "Side 1");
    assert!(mesh.a.host.store().card(&side_id).is_none(), "nothing on A");

    send(&mut ws, json!({"type":"fork_thread","reqId":"fork","clientRequestId":"fork-key","threadId":id,"machine":remote()})).await;
    let fork = command_result(&mut ws, "fork").await;
    assert_eq!(fork["ok"], true, "{fork}");
    let fork_id: ThreadId = serde_json::from_value(fork["value"]["threadId"].clone()).unwrap();
    let fork_card =
        serde_json::to_value(mesh.b.host.store().card(&fork_id).expect("fork on B")).unwrap();
    assert_eq!(
        fork_card["forkedFrom"]["threadId"],
        json!(id),
        "{fork_card}"
    );
    assert!(mesh.a.host.store().card(&fork_id).is_none(), "nothing on A");

    // The same key again is the same fork (the owner's durable receipt), not a second one.
    send(&mut ws, json!({"type":"fork_thread","reqId":"fork-2","clientRequestId":"fork-key","threadId":id,"machine":remote()})).await;
    let again = command_result(&mut ws, "fork-2").await;
    assert_eq!(
        again["value"]["threadId"], fork["value"]["threadId"],
        "{again}"
    );

    // A member the owner does not let control its threads creates nothing there.
    mesh.access.set_member_role("node-a", PeerRole::Worker);
    let before = mesh.b.host.store().cards().len();
    send(&mut ws, json!({"type":"fork_thread","reqId":"w-fork","clientRequestId":"w-fork","threadId":id,"machine":remote()})).await;
    let refused = command_result(&mut ws, "w-fork").await;
    assert_eq!(refused["ok"], false, "{refused}");
    send(&mut ws, json!({"type":"start_thread","reqId":"w-side","clientRequestId":"w-side","kind":"user","sideChatOf":id,"machine":remote()})).await;
    let refused = command_result(&mut ws, "w-side").await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(mesh.b.host.store().cards().len(), before);
    drop(ws);
    mesh.close().await;
}

/// Questions and approvals shown on A are answered by B's engine, through the real peer endpoint.
#[tokio::test]
async fn remote_question_and_approval_are_viewed_and_answered_on_the_owner() {
    use goat2_contracts::{RequestKind, RequestOutcome};
    use goat2_host::engine::EngineEvent;

    let mesh = Mesh::new().await;
    let (id, _caller) = running_thread_with_caller(&mesh.b).await;
    let mut ws = mesh.connect().await;
    for (kind, key, outcome, text) in [
        (
            RequestKind::Question,
            "question-key",
            "answered",
            Some("left"),
        ),
        (RequestKind::Approval, "approval-key", "accept", None),
    ] {
        mesh.b.fake.emit(
            &id,
            EngineEvent::RequestOpened {
                turn_id: mesh.b.fake.active_turn(&id).unwrap(),
                key: key.into(),
                item_id: None,
                kind: kind.clone(),
                summary: key.into(),
                item: None,
            },
        );
        let request_id = until("owner request opened", || {
            mesh.b
                .host
                .store()
                .fold(&id)?
                .open_requests
                .iter()
                .find(|request| request.kind == kind)
                .map(|request| request.request_id.clone())
        })
        .await;
        send(
            &mut ws,
            json!({"type":"subscribe_thread","subId":key,"threadId":id,"machine":remote()}),
        )
        .await;
        let mut seen = false;
        loop {
            let frame = receive(&mut ws).await;
            if frame["type"] == "thread_event" && frame.to_string().contains(request_id.as_str()) {
                seen = true;
            }
            if frame["type"] == "thread_caught_up" && frame["subId"] == key {
                break;
            }
            assert_ne!(frame["type"], "error", "{frame}");
        }
        assert!(seen, "the remote view includes {key}");
        send(&mut ws, json!({"type":"unsubscribe","subId":key})).await;
        send(&mut ws, json!({"type":"resolve_request","reqId":key,"clientRequestId":key,"threadId":id,"machine":remote(),"requestId":request_id,"outcome":outcome,"text":text})).await;
        let answer = command_result(&mut ws, key).await;
        assert_eq!(answer["ok"], true, "{answer}");
        let expected = if kind == RequestKind::Question {
            RequestOutcome::Answered
        } else {
            RequestOutcome::Accept
        };
        until("owner engine answered", || {
            mesh.b
                .fake
                .calls()
                .iter()
                .any(|call| {
                    matches!(call,
            FakeCall::Answer { thread_id, key: answered_key, outcome, .. }
                if thread_id == &id && answered_key == key && *outcome == expected)
                })
                .then_some(())
        })
        .await;
        assert!(
            mesh.b
                .host
                .store()
                .fold(&id)
                .unwrap()
                .open_requests
                .iter()
                .all(|request| request.request_id != request_id)
        );
        assert!(mesh.a.host.store().card(&id).is_none());
    }
    drop(ws);
    mesh.close().await;
}

/// Owner report 2026-12-05 (P1, stranded a landing desk): a thread on another machine whose engine could not start
/// waits on a resend hold ("The engine could not start. Retry or drop?"). The person's view of that thread gets the
/// hold, and Retry/Drop (resolve_request with the machine) run on the thread's machine.
#[tokio::test]
async fn a_remote_thread_s_resend_hold_reaches_the_view_and_is_answered_on_its_machine() {
    let mesh = Mesh::new().await;
    mesh.b.fake.set_script(FakeScript {
        fail_start: Some("engine missing".into()),
        auto_finish: false,
        ..FakeScript::default()
    });
    let id = mesh
        .b
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            attachments: None,
            context_records: None,
            interaction_mode: None,
            machine: None,
            req_id: "start-fail".into(),
            client_request_id: "start-fail".into(),
            kind: ThreadKind::User,
            title: Some("Desk B".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("land the train".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let request_id = until("resend hold", || {
        let fold = mesh.b.host.store().fold(&id)?;
        fold.open_requests
            .iter()
            .find(|r| r.kind == goat2_contracts::RequestKind::Resend)
            .map(|r| r.request_id.as_str().to_owned())
    })
    .await;

    let mut ws = mesh.connect().await;
    send(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":id,"machine":remote()}),
    )
    .await;
    let mut seen_hold = false;
    loop {
        let frame = receive(&mut ws).await;
        let text = frame.to_string();
        if text.contains(&request_id) && text.contains("\"resend\"") {
            seen_hold = true;
        }
        if frame["type"] == "thread_caught_up" || frame["type"] == "error" {
            assert_eq!(frame["type"], "thread_caught_up", "{frame}");
            break;
        }
    }
    assert!(
        seen_hold,
        "the remote view carries the resend hold {request_id}"
    );

    mesh.b.fake.set_script(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    send(&mut ws, json!({"type":"resolve_request","reqId":"drop","clientRequestId":"drop-key","threadId":id,"machine":remote(),"requestId":request_id,"outcome":"dropped"})).await;
    let dropped = command_result(&mut ws, "drop").await;
    assert_eq!(dropped["ok"], true, "{dropped}");
    let fold = mesh.b.host.store().fold(&id).unwrap();
    assert!(
        fold.open_requests
            .iter()
            .all(|r| r.kind != goat2_contracts::RequestKind::Resend),
        "the hold closed on its machine"
    );
    assert!(mesh.a.host.store().card(&id).is_none());
    drop(ws);
    mesh.close().await;
}

/// ui_thread_control.more_commands/1: a person's drag of a pinned thread that lives on another machine and Stop on its
/// held Codex turn run on that machine (GOAT 1 addresses both to the thread's own environment).
#[tokio::test]
async fn pinned_reorder_and_held_turn_stop_of_a_remote_thread_run_on_its_machine() {
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    mesh.b
        .host
        .command(serde_json::from_value(json!({"type":"pin_thread","reqId":"pin","clientRequestId":"pin","threadId":id,"orderKey":"m0"})).unwrap())
        .await
        .unwrap();
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type":"reorder_pinned_thread","reqId":"order","clientRequestId":"order-key","threadId":id,"machine":remote(),"orderKey":"a0"})).await;
    let ordered = command_result(&mut ws, "order").await;
    assert_eq!(ordered["ok"], true, "{ordered}");
    assert_eq!(
        mesh.b
            .host
            .store()
            .card(&id)
            .unwrap()
            .pin_order_key
            .as_deref(),
        Some("a0")
    );
    // No held turn there: the owner answers "none" (this host, which has no such thread, would say thread_not_found).
    send(&mut ws, json!({"type":"stop_held_turn","reqId":"held","clientRequestId":"held-key","threadId":id,"machine":remote(),"nativeTurnId":"turn-x"})).await;
    let held = command_result(&mut ws, "held").await;
    assert_eq!(held["ok"], true, "{held}");
    assert_eq!(held["value"]["stopHeldTurnOutcome"], "none", "{held}");
    assert!(mesh.a.host.store().card(&id).is_none());
    drop(ws);
    mesh.close().await;
}

/// Review P2 (S4): a held Codex turn of a thread on another machine is really stopped there: a wrong native turn id
/// answers "none" and calls nothing, the held turn's id answers "stopping" and reaches that machine's engine session.
#[tokio::test]
async fn a_remote_thread_s_held_codex_turn_is_stopped_on_its_machine() {
    use goat2_contracts::{RunStartHold, RunStartHoldReason};
    use goat2_host::engine::EngineEvent;
    let mesh = Mesh::new().await;
    let hold = mesh.b.fake.hold_all_turn_starts();
    let id = mesh
        .b
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            attachments: None,
            context_records: None,
            interaction_mode: None,
            machine: None,
            req_id: "start-held".into(),
            client_request_id: "start-held".into(),
            kind: ThreadKind::User,
            title: Some("Held".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("held message".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let run_id = until("active run", || {
        mesh.b.host.store().card(&id)?.active_run_id.clone()
    })
    .await;
    until("start_turn held", || {
        (mesh.b.fake.turn_starts_held_by_all() == 1).then_some(())
    })
    .await;
    assert!(mesh.b.fake.emit(
        &id,
        EngineEvent::StartHoldChanged {
            run_id: run_id.clone(),
            hold: Some(RunStartHold {
                run_id: run_id.clone(),
                reason: RunStartHoldReason::UnownedTurn,
                native_turn_id: Some("native-held-1".into()),
            }),
        },
    ));
    let mut ws = mesh.connect().await;
    // The hold reaches the owner's runtime asynchronously: ask with the held turn's id until it answers "stopping"
    // (before that it answers "none" and calls nothing), each ask with its own key.
    let mut attempt = 0;
    let held = loop {
        attempt += 1;
        let req = format!("held-{attempt}");
        send(&mut ws, json!({"type":"stop_held_turn","reqId":req,"clientRequestId":req,"threadId":id,"machine":remote(),"nativeTurnId":"native-held-1"})).await;
        let held = command_result(&mut ws, &req).await;
        assert_eq!(held["ok"], true, "{held}");
        if held["value"]["stopHeldTurnOutcome"] == "stopping" {
            break held;
        }
        assert_eq!(held["value"]["stopHeldTurnOutcome"], "none", "{held}");
        assert!(attempt < 500, "the hold never reached the owner");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(held["value"]["stopHeldTurnOutcome"], "stopping", "{held}");
    let stops = |calls: Vec<FakeCall>| {
        calls
            .into_iter()
            .filter(|c| matches!(c, FakeCall::StopHeldTurn { .. }))
            .count()
    };
    assert!(mesh.b.fake.calls().iter().any(|c| matches!(
        c,
        FakeCall::StopHeldTurn { thread_id, native_turn_id } if thread_id == &id && native_turn_id == "native-held-1"
    )));
    assert_eq!(stops(mesh.b.fake.calls()), 1);
    // A wrong native turn id answers "none" and reaches no engine session.
    send(&mut ws, json!({"type":"stop_held_turn","reqId":"wrong","clientRequestId":"wrong-key","threadId":id,"machine":remote(),"nativeTurnId":"native-other"})).await;
    let wrong = command_result(&mut ws, "wrong").await;
    assert_eq!(wrong["value"]["stopHeldTurnOutcome"], "none", "{wrong}");
    assert_eq!(stops(mesh.b.fake.calls()), 1, "the wrong id called nothing");
    drop(hold);
    drop(ws);
    mesh.close().await;
}

async fn start_remote_child(host: &Host, parent: &ThreadId) -> ThreadId {
    host.command(ClientFrame::StartThread {
        additional_workspace_roots: None,
        attachments: None,
        context_records: None,
        interaction_mode: None,
        machine: None,
        req_id: "child-start".into(),
        client_request_id: "child-start".into(),
        kind: ThreadKind::Worker,
        title: Some("Child".into()),
        bot_id: None,
        parent: Some(parent.clone()),
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "test-model".into(),
            options: None,
        }),
        runtime_mode: None,
        cwd: Some("/tmp".into()),
        text: Some("do the child task".into()),
        mode: None,
        workspace_strategy: None,
        project_id: None,
    })
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

async fn locate(ws: &mut UiSocket, req: &str, key: &str, id: &ThreadId) -> Value {
    send(
        ws,
        json!({"type":"locate_thread","reqId":req,"clientRequestId":key,"threadId":id}),
    )
    .await;
    command_result(ws, req).await
}

/// Fleet of 100 (owner 2026-12-05, docs/lanes/goat2_fleet_scale_100.md H9): with 99 other machines in the fleet, a
/// remote child without a card is still found on its machine; before, more than 32 candidates were refused with
/// too_many_machines. The 99 others never answer, so they come back as unreachable, within the 16-machine wire cap.
#[tokio::test]
async fn locate_finds_a_remote_child_in_a_fleet_of_100() {
    let mesh = Mesh::new_with_fleet(true).await;
    {
        let mut fleet = mesh.fleet_machines.lock().unwrap();
        for n in 0..99 {
            // Node ids that sort before device-b, so it is never asked first by accident of order.
            fleet.push(MachineRef {
                node_id: format!("a-fleet-{n:03}"),
                name: format!("Worker {n:03}"),
            });
        }
        assert_eq!(fleet.len(), 100);
    }
    let lane = start_thread(&mesh.b.host).await;
    let child = start_remote_child(&mesh.b.host, &lane).await;
    let mut ws = mesh.connect().await;
    let started = std::time::Instant::now();
    let result = locate(&mut ws, "locate-100", "locate-100-key", &child).await;
    let elapsed = started.elapsed();
    assert_eq!(
        result["value"]["threadLocation"]["outcome"], "remote",
        "{result}"
    );
    assert_eq!(
        result["value"]["threadLocation"]["machine"]["nodeId"],
        "device-b"
    );
    let unreachable = result["value"]["threadLocation"]["unreachable"]
        .as_array()
        .expect("the 99 silent machines are reported");
    assert_eq!(unreachable.len(), 16, "{result}");
    // The 83 past the wire cap are counted, never silently cut (H9 fix-forward).
    assert_eq!(
        result["value"]["threadLocation"]["unreachableOmitted"], 83,
        "{result}"
    );
    eprintln!("locate over 100 machines: {elapsed:?}");
}

/// Every other machine takes this long to fail its dial (a relayed peer that never answers).
struct SlowFleetDialer {
    inner: Arc<LoopbackDialer>,
    delay: Duration,
}
#[async_trait]
impl PeerDialer for SlowFleetDialer {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        self.inner.resolve_ui_device(device_id)
    }
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        if host == "device-b" {
            return self.inner.open_rpc_stream(host).await;
        }
        tokio::time::sleep(self.delay).await;
        Err(RemoteDialError::UnknownPeer(host.to_owned()))
    }
}

/// Fleet of 100 with 300 ms dials and the owner ranked last (its node id sorts after the 99 others): every machine is
/// still asked inside the 8 s budget, 8 at a time, so the owner is found (the old code refused past 32 candidates).
#[tokio::test]
async fn locate_in_a_slow_fleet_of_100_still_reaches_the_last_ranked_owner() {
    let mesh = Mesh::new_with_fleet(true).await;
    {
        let mut fleet = mesh.fleet_machines.lock().unwrap();
        for n in 0..99 {
            fleet.push(MachineRef {
                node_id: format!("a-fleet-{n:03}"),
                name: format!("Worker {n:03}"),
            });
        }
    }
    let lane = start_thread(&mesh.b.host).await;
    let child = start_remote_child(&mesh.b.host, &lane).await;
    mesh.a.host.set_peer_dialer(Arc::new(SlowFleetDialer {
        inner: mesh.dialer.clone(),
        delay: Duration::from_millis(300),
    }));
    let mut ws = mesh.connect().await;
    let started = std::time::Instant::now();
    let result = locate(&mut ws, "slow-100", "slow-100-key", &child).await;
    let elapsed = started.elapsed();
    assert_eq!(
        result["value"]["threadLocation"]["outcome"], "remote",
        "{result}"
    );
    assert!(elapsed < Duration::from_secs(8), "{elapsed:?}");
    eprintln!("locate over 100 machines at 300 ms per dial: {elapsed:?}");
}

#[tokio::test]
async fn locate_remote_thread_without_a_card() {
    use std::sync::atomic::Ordering;
    let mesh = Mesh::new_with_fleet(true).await;
    let lane = start_thread(&mesh.b.host).await;
    let child = start_remote_child(&mesh.b.host, &lane).await;
    assert_eq!(
        mesh.b
            .host
            .store()
            .card(&child)
            .unwrap()
            .parent
            .unwrap()
            .thread_id,
        lane
    );
    assert!(mesh.a.host.store().card(&child).is_none());
    let mut ws = mesh.connect().await;
    let result = locate(&mut ws, "locate", "locate-key", &child).await;
    assert_eq!(
        result["value"]["threadLocation"]["outcome"], "remote",
        "{result}"
    );
    let machine = result["value"]["threadLocation"]["machine"].clone();
    assert_eq!(machine["nodeId"], "device-b");
    assert_eq!(machine["name"], "device-b");
    let dials = mesh.dialer.dials.load(Ordering::SeqCst);
    let cached = locate(&mut ws, "repeat", "locate-key", &child).await;
    assert_eq!(
        cached["value"]["threadLocation"],
        result["value"]["threadLocation"]
    );
    assert_eq!(mesh.dialer.dials.load(Ordering::SeqCst), dials);
    let conflict = locate(&mut ws, "conflict", "locate-key", &lane).await;
    assert_eq!(
        conflict["error"]["reason"], "idempotency_conflict",
        "{conflict}"
    );
    send(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"child","threadId":child,"machine":machine}),
    )
    .await;
    caught_up(&mut ws, "child").await;
    send(&mut ws, json!({"type":"unsubscribe","subId":"child"})).await;

    let missing: ThreadId = serde_json::from_value(json!("not-held")).unwrap();
    let result = locate(&mut ws, "missing", "missing-key", &missing).await;
    assert_eq!(
        result["value"]["threadLocation"]["outcome"], "not_found",
        "{result}"
    );
    assert!(
        result["value"]["threadLocation"]
            .get("unreachable")
            .is_none()
    );

    let local = start_thread(&mesh.a.host).await;
    let before = mesh.dialer.dials.load(Ordering::SeqCst);
    let result = locate(&mut ws, "local", "local-key", &local).await;
    assert_eq!(
        result["value"]["threadLocation"]["outcome"], "local",
        "{result}"
    );
    assert_eq!(mesh.dialer.dials.load(Ordering::SeqCst), before);

    mesh.access.set_member_role("node-a", PeerRole::Voter);
    let result = locate(&mut ws, "denied", "denied-key", &lane).await;
    assert_eq!(
        result["value"]["threadLocation"]["outcome"], "not_found",
        "{result}"
    );
    assert_eq!(
        result["value"]["threadLocation"]["unreachable"][0]["nodeId"],
        "device-b"
    );
    mesh.access.set_member_role("node-a", PeerRole::Peer);
    mesh.dialer.online.store(false, Ordering::SeqCst);
    let offline: ThreadId = serde_json::from_value(json!("offline-missing")).unwrap();
    let result = locate(&mut ws, "offline", "offline-key", &offline).await;
    assert_eq!(
        result["value"]["threadLocation"]["outcome"], "not_found",
        "{result}"
    );
    assert_eq!(
        result["value"]["threadLocation"]["unreachable"][0]["nodeId"],
        "device-b"
    );
    drop(ws);
    mesh.close().await;
}

#[tokio::test]
async fn relayed_cards_take_precedence_over_cache_and_fail_closed_on_duplicates() {
    use std::sync::atomic::Ordering;
    let mesh = Mesh::new_with_fleet(true).await;
    let id = start_thread(&mesh.b.host).await;
    let mut ws = mesh.connect().await;
    let result = locate(&mut ws, "first", "first-key", &id).await;
    assert_eq!(
        result["value"]["threadLocation"]["outcome"], "remote",
        "{result}"
    );
    let count = mesh.dialer.dials.load(Ordering::SeqCst);
    let card = mesh.b.host.store().card(&id).unwrap();
    let mut b = mesh
        .cards
        .attach(MachineRef {
            node_id: "device-b".into(),
            name: "B".into(),
        })
        .unwrap();
    let mut c = mesh
        .cards
        .attach(MachineRef {
            node_id: "device-c".into(),
            name: "C".into(),
        })
        .unwrap();
    b.apply(|cards| (cards.changed(card.clone()), ()));
    c.apply(|cards| (cards.changed(card), ()));
    let result = locate(&mut ws, "second", "second-key", &id).await;
    let location = &result["value"]["threadLocation"];
    assert_eq!(location["outcome"], "ambiguous", "{result}");
    assert!(location.get("machine").is_none());
    assert_eq!(location["owners"].as_array().unwrap().len(), 2);
    assert_eq!(mesh.dialer.dials.load(Ordering::SeqCst), count);
    drop(c);
    let result = locate(&mut ws, "third", "third-key", &id).await;
    assert_eq!(
        result["value"]["threadLocation"]["machine"]["nodeId"],
        "device-b"
    );
    assert_eq!(mesh.dialer.dials.load(Ordering::SeqCst), count);
    drop(b);
    drop(ws);
    mesh.close().await;
}

struct ExtraDialer {
    held: bool,
    calls: Arc<Mutex<Vec<String>>>,
}
#[async_trait]
impl PeerDialer for ExtraDialer {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        self.calls.lock().unwrap().push(host.to_owned());
        if !self.held {
            return Err(RemoteDialError::UnknownPeer(host.to_owned()));
        }
        let name = host.to_owned();
        let (client, server) = tokio::io::duplex(1 << 16);
        let device = name.clone();
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = json!({"type":"mesh_hello","machine":{"nodeId":device,"name":"Owner C"},"hello":{"protocolVersion":1,"minProtocolVersion":1,"capabilities":[goat2_host::ws::peer::MESH_CAP_UI_THREAD_VIEW],"hostVersion":"test"}});
            ws.send(Message::Text(hello.to_string().into()))
                .await
                .unwrap();
            if let Some(Ok(Message::Text(_))) = ws.next().await {
                ws.send(Message::Text(
                    json!({"type":"thread_caught_up","subId":"locate"})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            }
            while ws.next().await.is_some() {}
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: name.clone(),
            peer_name: name.clone(),
            expect_device: Some(name),
        })
    }
}

#[tokio::test]
async fn locate_relayed_owner_still_probes_other_candidates_and_does_not_cache_incomplete() {
    let mesh = Mesh::new_with_fleet(true).await;
    let id = start_thread(&mesh.b.host).await;
    let card = mesh.b.host.store().card(&id).unwrap();
    let mut feed = mesh
        .cards
        .attach(MachineRef {
            node_id: "device-b".into(),
            name: "B".into(),
        })
        .unwrap();
    feed.apply(|cards| (cards.changed(card), ()));
    mesh.fleet_machines.lock().unwrap().push(MachineRef {
        node_id: "device-c".into(),
        name: "C".into(),
    });
    let calls = Arc::new(Mutex::new(Vec::new()));
    mesh.a.host.set_peer_dialer(Arc::new(ExtraDialer {
        held: true,
        calls: calls.clone(),
    }));
    let mut ws = mesh.connect().await;
    let result = locate(&mut ws, "amb", "amb-key", &id).await;
    assert_eq!(
        result["value"]["threadLocation"]["outcome"], "ambiguous",
        "{result}"
    );
    assert_eq!(
        result["value"]["threadLocation"]["owners"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(&*calls.lock().unwrap(), &["device-c"]);
    mesh.a.host.set_peer_dialer(Arc::new(ExtraDialer {
        held: false,
        calls: calls.clone(),
    }));
    let result = locate(&mut ws, "partial", "partial-key", &id).await;
    assert_eq!(
        result["value"]["threadLocation"]["outcome"], "remote",
        "{result}"
    );
    assert_eq!(
        result["value"]["threadLocation"]["unreachable"][0]["nodeId"],
        "device-c"
    );
    let result = locate(&mut ws, "again", "partial-key", &id).await;
    assert_eq!(
        result["value"]["threadLocation"]["unreachable"][0]["nodeId"],
        "device-c"
    );
    assert_eq!(calls.lock().unwrap().len(), 3);
    drop(feed);
    drop(ws);
    mesh.close().await;
}

#[tokio::test]
async fn locate_asks_every_candidate_and_caps_only_the_reported_list() {
    let mesh = Mesh::new_with_fleet(true).await;
    let calls = Arc::new(Mutex::new(Vec::new()));
    mesh.a.host.set_peer_dialer(Arc::new(ExtraDialer {
        held: false,
        calls: calls.clone(),
    }));
    *mesh.fleet_machines.lock().unwrap() = (0..17)
        .map(|i| MachineRef {
            node_id: format!("node-{i:02}"),
            name: format!("Node {i}"),
        })
        .collect();
    let mut ws = mesh.connect().await;
    let missing: ThreadId = serde_json::from_value(json!("over-limit")).unwrap();
    let result = locate(&mut ws, "over", "over-key", &missing).await;
    // Every machine is asked (docs/lanes/goat2_fleet_scale_100.md H9); only the reported list keeps the 16-machine
    // wire cap, best ranked first (here all equal, so by node id).
    assert_eq!(calls.lock().unwrap().len(), 17);
    let unreachable = result["value"]["threadLocation"]["unreachable"]
        .as_array()
        .unwrap();
    assert_eq!(unreachable.len(), 16, "{result}");
    assert!(
        unreachable.iter().any(|m| m["nodeId"] == "node-00"),
        "{result}"
    );
    assert_eq!(
        result["value"]["threadLocation"]["unreachableOmitted"], 1,
        "{result}"
    );
    *mesh.fleet_machines.lock().unwrap() = (0..33)
        .map(|i| MachineRef {
            node_id: format!("many-{i:02}"),
            name: format!("Node {i}"),
        })
        .collect();
    let too_many: ThreadId = serde_json::from_value(json!("too-many")).unwrap();
    let asked = locate(&mut ws, "too-many", "too-many-key", &too_many).await;
    assert_eq!(
        asked["value"]["threadLocation"]["outcome"], "not_found",
        "{asked}"
    );
    assert_eq!(calls.lock().unwrap().len(), 17 + 33);
    drop(ws);
    mesh.close().await;
}

struct PendingDialer {
    started: Arc<std::sync::atomic::AtomicUsize>,
    active: Arc<std::sync::atomic::AtomicUsize>,
}
struct PendingGuard(Arc<std::sync::atomic::AtomicUsize>);
impl Drop for PendingGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}
#[async_trait]
impl PeerDialer for PendingDialer {
    async fn open_rpc_stream(&self, _host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        use std::sync::atomic::Ordering;
        self.active.fetch_add(1, Ordering::SeqCst);
        let _guard = PendingGuard(self.active.clone());
        self.started.fetch_add(1, Ordering::SeqCst);
        std::future::pending().await
    }
}

#[tokio::test]
async fn locate_limits_inflight_requests_and_aborts_them_on_disconnect() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mesh = Mesh::new_with_fleet(true).await;
    let started = Arc::new(AtomicUsize::new(0));
    let active = Arc::new(AtomicUsize::new(0));
    mesh.a.host.set_peer_dialer(Arc::new(PendingDialer {
        started: started.clone(),
        active: active.clone(),
    }));
    let mut ws = mesh.connect().await;
    for n in 0..8 {
        send(&mut ws, json!({"type":"locate_thread","reqId":format!("r{n}"),"clientRequestId":format!("k{n}"),"threadId":format!("t{n}")})).await;
    }
    until("eight probes started", || {
        (started.load(Ordering::SeqCst) == 8).then_some(())
    })
    .await;
    let mut second = mesh.connect().await;
    send(&mut second, json!({"type":"locate_thread","reqId":"busy","clientRequestId":"busy-key","threadId":"busy-thread"})).await;
    let result = tokio::time::timeout(Duration::from_secs(2), command_result(&mut second, "busy"))
        .await
        .expect("busy refusal must arrive before peer timeouts");
    assert_eq!(active.load(Ordering::SeqCst), 8);
    assert_eq!(result["error"]["reason"], "busy", "{result}");
    assert_eq!(result["error"]["retryable"], true);
    drop(ws);
    tokio::time::timeout(
        Duration::from_secs(2),
        until("probes cancelled after disconnect", || {
            (active.load(Ordering::SeqCst) == 0).then_some(())
        }),
    )
    .await
    .expect("disconnect must cancel before the three-second peer timeout");
    drop(second);
    mesh.close().await;
}

#[tokio::test]
async fn locating_a_cold_remote_thread_refills_the_live_cards_stream() {
    cold_card_refill(true).await;
}

#[tokio::test]
async fn subscribing_to_a_cold_remote_thread_refills_the_live_cards_stream() {
    cold_card_refill(false).await;
}

async fn cold_card_refill(locate_first: bool) {
    use goat2_mesh::connect::{DialGate, DialRank};
    use goat2_mesh::link::{LinkStats, run_link};
    let mesh = Mesh::new_with_fleet_cap(true, 1).await;
    let first = start_thread(&mesh.b.host).await;
    let second = start_remote_child(&mesh.b.host, &first).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let app = router(Arc::new(mesh.b.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let source = goat2_host::remote_links::WsCardSource::new(&url, "ui-token").unwrap();
    let feed = mesh
        .cards
        .attach(MachineRef {
            node_id: "device-b".into(),
            name: "device-b".into(),
        })
        .unwrap();
    let link = tokio::spawn(run_link(
        feed,
        source,
        DialGate::default(),
        DialRank::Direct,
        Arc::new(Mutex::new(LinkStats::default())),
    ));
    until("remote card link caught up with an omitted card", || {
        let answer = mesh.cards.answer(None);
        answer
            .machines
            .first()
            .filter(|m| m.synced && m.omitted >= 1)
            .map(|_| ())
    })
    .await;
    let cold = if mesh.cards.thread_machines(&first)[0].1 {
        second
    } else {
        first
    };
    assert!(!mesh.cards.thread_machines(&cold)[0].1);
    let mut ws = mesh.connect().await;
    send(
        &mut ws,
        json!({"type":"subscribe_cards","subId":"cards","includeRemote":true}),
    )
    .await;
    loop {
        let frame = receive(&mut ws).await;
        assert!(
            frame["type"] != "card_changed" || frame["card"]["id"] != cold.as_str(),
            "cold card was already present: {frame}"
        );
        if frame["type"] == "cards_caught_up" && frame["subId"] == "cards" {
            break;
        }
    }
    if locate_first {
        send(&mut ws, json!({"type":"locate_thread","reqId":"locate-cold","clientRequestId":"locate-cold","threadId":cold})).await;
    } else {
        send(&mut ws, json!({"type":"subscribe_thread","subId":"cold-thread","threadId":cold,"machine":{"nodeId":"device-b","name":"device-b"}})).await;
    }
    let mut located = false;
    let mut delivered = false;
    while !located || !delivered {
        let frame = receive(&mut ws).await;
        if frame["type"] == "command_result" && frame["reqId"] == "locate-cold" {
            assert_eq!(
                frame["value"]["threadLocation"]["outcome"], "remote",
                "{frame}"
            );
            located = true;
        }
        if !locate_first && frame["type"] == "thread_caught_up" && frame["subId"] == "cold-thread" {
            located = true;
        }
        if frame["type"] == "card_changed" && frame["card"]["id"] == cold.as_str() {
            assert_eq!(frame["card"]["machine"]["nodeId"], "device-b");
            delivered = true;
        }
    }
    link.abort();
    server.abort();
    drop(ws);
    mesh.close().await;
}

/// GOAT 1 #3148 (P1-03.4): a phone's message to a thread on another machine is checked when it arrives, then sent
/// after the peer dial (and any attachment upload). A phone removed meanwhile must not get it through: the send
/// reads the caller's authority again and nothing reaches the owner.
#[tokio::test]
async fn a_message_from_a_caller_whose_authority_ended_never_reaches_the_owner() {
    use goat2_host_mesh::caller_authority::CallerAuthority;
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    let frame: Command = serde_json::from_value(json!({"type":"send_input","reqId":"q","clientRequestId":"revoked-key","threadId":id,"machine":remote(),"text":"from a removed phone","mode":"followup"})).unwrap();

    let reply = CallerAuthority::new(|| false)
        .scope(mesh.a.host.command(frame.clone()))
        .await;
    let error = reply.expect_err("a caller whose authority ended is refused");
    assert_eq!(
        error.code,
        goat2_contracts::AgentSurfaceErrorCode::PermissionDenied,
        "{error:?}"
    );
    assert!(!error.retryable, "{error:?}");
    assert!(b_queue(&mesh, &id).is_empty(), "{:?}", b_queue(&mesh, &id));
    assert!(b_steers(&mesh, &id).is_empty());

    // The same message from a caller still allowed arrives.
    let frame: Command = serde_json::from_value(json!({"type":"send_input","reqId":"q2","clientRequestId":"allowed-key","threadId":id,"machine":remote(),"text":"from a listed phone","mode":"followup"})).unwrap();
    CallerAuthority::new(|| true)
        .scope(mesh.a.host.command(frame))
        .await
        .expect("a listed caller's message is sent");
    until("the allowed message on the owner", || {
        (!b_queue(&mesh, &id).is_empty() || !b_steers(&mesh, &id).is_empty()).then_some(())
    })
    .await;
    mesh.close().await;
}

// ------------------------------------------------------------------ GOAT Artifacts P1-C (owner serving)

fn create_artifact(host: &Host, text: &str) -> (String, String) {
    let written = host
        .artifact_store()
        .expect("artifact store")
        .create(goat2_host_store::artifacts::CreateArtifact {
            request: None,
            title: "Remote".into(),
            kind: goat2_contracts::ArtifactKind::Html,
            project_id: None,
            project_from_thread: false,
            thread_id: None,
            origin: Default::default(),
            capabilities: goat2_contracts::ArtifactCapabilities {
                storage: true,
                ..Default::default()
            },
            labels: Default::default(),
            text: text.into(),
        })
        .unwrap();
    (
        written.artifact.artifact_id.0,
        written.version.content_sha256,
    )
}

fn remote_render(req_id: &str, artifact_id: &str, machine: Value) -> Value {
    json!({
        "type": "artifact_render_open",
        "reqId": req_id,
        "clientRequestId": format!("{req_id}-key"),
        "artifactId": artifact_id,
        "shell": {"kind": "desktop", "origin": "goat2://app"},
        "capabilities": {"storage": true},
        "machine": machine,
    })
}

/// P1-C: an artifact B owns renders from A only after A read it over the peer link and its whole
/// text matched B's SHA-256; A serves it from its own render route with A's frame policy and grants
/// no storage bridge for it. A's URL means nothing to B.
#[tokio::test]
async fn an_artifact_another_machine_owns_renders_after_its_sha256_matches() {
    let mesh = Mesh::with_artifacts().await;
    // Over one 512 KiB chunk, so the read takes two chunks pinned to one version.
    let text = format!("<!doctype html><p>{}</p>", "é".repeat(300 * 1024));
    let (id, sha) = create_artifact(&mesh.b.host, &text);
    let mut ws = mesh.connect().await;
    send(&mut ws, remote_render("rr", &id, remote())).await;
    let opened = command_result(&mut ws, "rr").await;
    assert_eq!(opened["ok"], true, "{opened}");
    let render = &opened["value"]["artifactRender"];
    assert_eq!(render["contentSha256"], sha.as_str());
    assert_eq!(
        render["capabilities"]["storage"], false,
        "storage stays with its owner"
    );
    assert!(render.get("bridgeHandle").is_none());
    let url = render["renderUrl"].as_str().unwrap().to_owned();

    let serve = |host: &Host| {
        let app = host.artifact_render_router();
        async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            addr
        }
    };
    let a_http = serve(&mesh.a.host).await;
    let b_http = serve(&mesh.b.host).await;
    let page = reqwest::get(format!("http://{a_http}{url}")).await.unwrap();
    assert_eq!(page.status(), 200);
    assert!(
        page.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .ends_with("; frame-ancestors goat2://app")
    );
    assert!(page.headers().get("access-control-allow-origin").is_none());
    // A's frame is B's verified text with A's egress lockdown right after the doctype.
    assert_eq!(
        page.text().await.unwrap(),
        text.replacen(
            "<!doctype html>",
            &format!(
                "<!doctype html>{}",
                goat2_host_assets::artifact_render::egress_lockdown_bootstrap()
            ),
            1
        )
    );
    assert_eq!(
        reqwest::get(format!("http://{b_http}{url}"))
            .await
            .unwrap()
            .status(),
        404
    );
    drop(ws);
    mesh.close().await;
}

/// P1-C fail closed: the tunnel down, an unknown machine, a machine whose hello names another
/// device, a member the owner revoked, and an owner with its store off: every one refuses the
/// render, and no URL is minted.
#[tokio::test]
async fn an_owner_that_cannot_be_reached_or_trusted_fails_closed() {
    let mesh = Mesh::with_artifacts().await;
    let (id, _) = create_artifact(&mesh.b.host, "<p>owned by B</p>");
    let mut ws = mesh.connect().await;
    // The Pen 2 tunnel cannot be opened.
    mesh.dialer
        .online
        .store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        refused_render(&mut ws, &id, "tunnel").await,
        "not_available"
    );
    mesh.dialer
        .online
        .store(true, std::sync::atomic::Ordering::SeqCst);

    // The stream reaches a machine whose hello names another device than the one pinned.
    *mesh.dialer.expected_device.lock().unwrap() = Some("device-c".into());
    assert_eq!(
        refused_render(&mut ws, &id, "identity").await,
        "not_available"
    );
    *mesh.dialer.expected_device.lock().unwrap() = Some("device-b".into());

    // A worker member may not read B's artifacts: B's peer router closes the stream before the
    // request reaches its handler (fail closed), so A reports the owner unreachable.
    mesh.access.set_member_role("node-a", PeerRole::Worker);
    let reason = refused_render(&mut ws, &id, "worker").await;
    assert!(
        matches!(reason.as_str(), "not_allowed" | "not_available"),
        "{reason}"
    );
    mesh.access.set_member_role("node-a", PeerRole::Peer);

    // A machine the mesh does not know.
    let unknown = {
        send(
            &mut ws,
            remote_render("unknown", &id, json!({"nodeId": "device-z", "name": "Z"})),
        )
        .await;
        command_result(&mut ws, "unknown").await
    };
    assert_eq!(unknown["ok"], false, "{unknown}");

    // Nothing was cached by any refusal: the same request works once everything is right.
    send(&mut ws, remote_render("ok", &id, remote())).await;
    assert_eq!(command_result(&mut ws, "ok").await["ok"], true);

    // B revokes A: nothing more, whatever A asks.
    mesh.access.revoke_member("node-a");
    send(&mut ws, remote_render("revoked", &id, remote())).await;
    let revoked = command_result(&mut ws, "revoked").await;
    assert_eq!(revoked["ok"], false, "{revoked}");
    assert!(revoked["value"].get("artifactRender").is_none());
    drop(ws);
    mesh.close().await;
}

/// The refusal reason of a remote render that must not mint anything.
async fn refused_render(ws: &mut UiSocket, id: &str, tag: &str) -> String {
    let req = format!("r-{tag}");
    send(ws, remote_render(&req, id, remote())).await;
    let answer = command_result(ws, &req).await;
    assert_eq!(answer["ok"], false, "{answer}");
    assert!(answer["value"].get("artifactRender").is_none());
    answer["error"]["reason"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn remote_artifact_commands_and_feed_run_on_owner() {
    let mesh = Mesh::with_artifacts().await;
    let mut ws = mesh.connect().await;
    let mut feed = mesh.connect().await;
    send(
        &mut feed,
        json!({"type":"subscribe_artifacts","subId":"artifact-feed","machine":remote()}),
    )
    .await;
    tokio::time::timeout(
        Duration::from_secs(10),
        mesh.bound.artifact_subscribed.notified(),
    )
    .await
    .expect("owner subscribed");
    let create = json!({"type":"artifact_create","reqId":"artifact-create","clientRequestId":"remote-create","machine":remote(),"title":"Remote","kind":"html","text":"old"});
    send(&mut ws, create.clone()).await;
    let made = command_result(&mut ws, "artifact-create").await;
    assert_eq!(made["ok"], true, "{made}");
    let id = made["value"]["artifactWrite"]["artifact"]["artifactId"]
        .as_str()
        .unwrap()
        .to_owned();
    let event = loop {
        let f = receive(&mut feed).await;
        if f["type"] == "artifact_updated" {
            break f;
        }
    };
    assert_eq!(event["subId"], "artifact-feed");
    assert_eq!(event["artifact"]["artifactId"], id);
    assert!(
        mesh.a
            .host
            .artifact_store()
            .unwrap()
            .get(&goat2_contracts::ArtifactId::new(&id))
            .is_err()
    );
    send(&mut ws, create).await;
    let replay = command_result(&mut ws, "artifact-create").await;
    assert_eq!(
        replay["value"]["artifactWrite"]["replayed"], true,
        "{replay}"
    );
    send(&mut ws, json!({"type":"artifact_list","reqId":"artifact-list","clientRequestId":"list","machine":remote()})).await;
    let list = command_result(&mut ws, "artifact-list").await;
    assert_eq!(
        list["value"]["artifactList"]["artifacts"][0]["artifactId"], id,
        "{list}"
    );
    let caller = Caller {
        // A real thread of the owner on B: one B does not know may not touch another's artifact.
        thread_id: start_thread(&mesh.b.host).await,
        run_id: goat2_contracts::RunId::new("artifact-run"),
        process_generation: 1,
        kind: ThreadKind::User,
    };
    let update = mesh.b.host.mcp().dispatch_extra(&caller, "artifact.update", json!({"artifactId":id,"expectedVersion":1,"text":"new","clientRequestId":"owner-update"})).await.unwrap();
    assert!(matches!(update, SurfaceResult::Ok { .. }), "{update:?}");
    let event = loop {
        let f = receive(&mut feed).await;
        if f["type"] == "artifact_updated" {
            break f;
        }
    };
    assert_eq!(
        event["artifact"]["latestVersion"], 2,
        "replay must not publish"
    );
    send(&mut ws, json!({"type":"artifact_get","reqId":"artifact-get","clientRequestId":"get","machine":remote(),"artifactId":id})).await;
    let detail = command_result(&mut ws, "artifact-get").await;
    assert_eq!(
        detail["value"]["artifactDetail"]["versions"][0]["version"], 2,
        "{detail}"
    );
    send(&mut ws, json!({"type":"artifact_restore","reqId":"artifact-restore","clientRequestId":"restore","machine":remote(),"artifactId":id,"version":1,"expectedVersion":2})).await;
    let restored = command_result(&mut ws, "artifact-restore").await;
    assert_eq!(
        restored["value"]["artifactWrite"]["version"]["version"], 3,
        "{restored}"
    );
    let event = loop {
        let f = receive(&mut feed).await;
        if f["type"] == "artifact_updated" {
            break f;
        }
    };
    assert_eq!(event["artifact"]["latestVersion"], 3);
    send(&mut ws, json!({"type":"artifact_read_text","reqId":"artifact-read","clientRequestId":"read","machine":remote(),"artifactId":id})).await;
    let text = command_result(&mut ws, "artifact-read").await;
    assert_eq!(text["value"]["artifactText"]["text"], "old", "{text}");
    send(&mut ws, json!({"type":"artifact_rename","reqId":"rename","clientRequestId":"rename","machine":remote(),"artifactId":id,"title":"Remote renamed"})).await;
    let renamed = command_result(&mut ws, "rename").await;
    assert_eq!(
        renamed["value"]["artifactDetail"]["artifact"]["title"], "Remote renamed",
        "{renamed}"
    );
    send(&mut ws, json!({"type":"artifact_set_starred","reqId":"star","clientRequestId":"star","machine":remote(),"artifactId":id,"starred":true})).await;
    let starred = command_result(&mut ws, "star").await;
    assert_eq!(
        starred["value"]["artifactDetail"]["artifact"]["starred"], true,
        "{starred}"
    );
    send(&mut ws, json!({"type":"artifact_update","reqId":"update","clientRequestId":"update","machine":remote(),"artifactId":id,"expectedVersion":3,"text":"remote edit"})).await;
    let updated = command_result(&mut ws, "update").await;
    assert_eq!(
        updated["value"]["artifactWrite"]["version"]["version"], 4,
        "{updated}"
    );
    send(&mut ws, json!({"type":"artifact_save_to_workspace","reqId":"save","clientRequestId":"save","machine":remote(),"artifactId":id,"threadId":"missing","path":"file"})).await;
    let saved = command_result(&mut ws, "save").await;
    assert_eq!(saved["error"]["reason"], "no_workspace", "{saved}");
    send(&mut ws, json!({"type":"artifact_delete","reqId":"stale-delete","clientRequestId":"stale-delete","machine":remote(),"artifactId":id,"expectedVersion":3})).await;
    let stale = command_result(&mut ws, "stale-delete").await;
    assert_eq!(stale["error"]["reason"], "version_conflict", "{stale}");
    mesh.bound
        .tamper_artifact
        .store(true, std::sync::atomic::Ordering::SeqCst);
    send(&mut ws, json!({"type":"artifact_read_text","reqId":"tampered","clientRequestId":"tampered","machine":remote(),"artifactId":id})).await;
    let tampered = command_result(&mut ws, "tampered").await;
    assert_eq!(
        tampered["error"]["reason"], "integrity_failed",
        "{tampered}"
    );
    mesh.bound
        .tamper_artifact
        .store(false, std::sync::atomic::Ordering::SeqCst);
    mesh.dialer
        .decoy_next
        .store(true, std::sync::atomic::Ordering::SeqCst);
    send(&mut ws, json!({"type":"artifact_list","reqId":"old-peer","clientRequestId":"old-peer","machine":remote()})).await;
    let old = command_result(&mut ws, "old-peer").await;
    assert_eq!(old["error"]["reason"], "remote_outdated", "{old}");
    tokio::time::timeout(Duration::from_secs(10), mesh.dialer.decoy_done.notified())
        .await
        .expect("old peer stream closed");
    assert!(
        !mesh
            .dialer
            .decoy_got_frame
            .load(std::sync::atomic::Ordering::SeqCst)
    );
    mesh.dialer
        .online
        .store(false, std::sync::atomic::Ordering::SeqCst);
    send(&mut ws, json!({"type":"artifact_list","reqId":"offline","clientRequestId":"offline","machine":remote()})).await;
    let offline = command_result(&mut ws, "offline").await;
    assert_eq!(offline["error"]["reason"], "not_available", "{offline}");
    mesh.access
        .set_members(["node-b".to_owned()].into_iter().collect());
    let ended = loop {
        let f = receive(&mut feed).await;
        if f["type"] == "error" && f["subId"] == "artifact-feed" {
            break f;
        }
    };
    assert_ne!(ended["code"], "artifacts_resync", "{ended}");
    mesh.close().await;
}

#[tokio::test]
async fn the_remote_artifact_library_runs_on_its_owner() {
    let mesh = Mesh::with_artifacts().await;
    let mut ws = mesh.connect().await;
    let ask = |mut frame: Value, req: &str| {
        frame["reqId"] = json!(req);
        frame["clientRequestId"] = json!(req);
        frame["machine"] = remote();
        frame
    };
    send(&mut ws, ask(json!({"type":"artifact_create","title":"Remote plan","kind":"html","text":"<p>remote text</p>"}), "create")).await;
    let made = command_result(&mut ws, "create").await;
    let artifact = made["value"]["artifactWrite"]["artifact"].clone();
    let id = &artifact["artifactId"];
    for (n, change) in [
        json!({"type":"artifact_set_purpose","artifactId":id,"purpose":"guide"}),
        json!({"type":"artifact_mark_opened","artifactId":id}),
        json!({"type":"artifact_set_archived","artifactId":id,"archived":true}),
    ]
    .into_iter()
    .enumerate()
    {
        let req = format!("change-{n}");
        send(&mut ws, ask(change, &req)).await;
        let changed = command_result(&mut ws, &req).await;
        assert_eq!(changed["ok"], true, "{changed}");
    }
    send(
        &mut ws,
        ask(
            json!({"type":"artifact_query","view":"archived","purpose":"guide","query":"PLAN"}),
            "query",
        ),
    )
    .await;
    let page = command_result(&mut ws, "query").await;
    let found = &page["value"]["artifactQuery"]["items"][0];
    assert_eq!(&found["artifactId"], id, "{page}");
    assert!(found["lastOpenedAtMs"].is_u64(), "{page}");
    send(&mut ws, ask(json!({"type":"artifact_facets"}), "facets")).await;
    let facets = command_result(&mut ws, "facets").await;
    assert_eq!(
        facets["value"]["artifactFacets"]["byView"][3],
        json!({"value":"archived","count":1}),
        "{facets}"
    );
    send(
        &mut ws,
        ask(
            json!({"type":"artifact_previews","versionIds":[artifact["latestVersionId"]]}),
            "previews",
        ),
    )
    .await;
    let previews = command_result(&mut ws, "previews").await;
    assert_eq!(
        previews["value"]["artifactPreviews"]["previews"][0]["text"], "remote text",
        "{previews}"
    );
    // This host's own library stays empty.
    let mut local = ask(json!({"type":"artifact_query","view":"archived"}), "local");
    local.as_object_mut().unwrap().remove("machine");
    send(&mut ws, local).await;
    let local = command_result(&mut ws, "local").await;
    assert_eq!(
        local["value"]["artifactQuery"]["items"],
        json!([]),
        "{local}"
    );
    // A machine without the library capability is told apart, and gets nothing.
    mesh.dialer
        .decoy_next
        .store(true, std::sync::atomic::Ordering::SeqCst);
    send(&mut ws, ask(json!({"type":"artifact_query"}), "old-peer")).await;
    let old = command_result(&mut ws, "old-peer").await;
    assert_eq!(old["error"]["reason"], "remote_outdated", "{old}");
    tokio::time::timeout(Duration::from_secs(10), mesh.dialer.decoy_done.notified())
        .await
        .expect("old peer stream closed");
    assert!(
        !mesh
            .dialer
            .decoy_got_frame
            .load(std::sync::atomic::Ordering::SeqCst)
    );
    mesh.close().await;
}

/// Remote live access (owner opt-out): B lowering its desktop to off ends A's live picture of B's
/// thread and refuses a new one; view refuses a takeover, and control allows it again.
#[tokio::test]
async fn a_remote_live_preview_follows_the_owners_remote_live_access() {
    use goat2_contracts::LiveAccessMode;
    let mesh = Mesh::new().await;
    let id = start_thread(&mesh.b.host).await;
    let mut ws = mesh.connect().await;
    let subscribe = |sub: &str| json!({"type":"subscribe_preview_frames","subId":sub,"threadId":id,"machine":remote(),"maxWidth":160,"frameIntervalMs":500});
    send(&mut ws, subscribe("pf")).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = receive(&mut ws).await;
            assert_ne!(frame["type"], "error", "{frame}");
            if frame["type"] == "preview_frame" && frame["event"]["type"] == "frame" {
                return;
            }
        }
    })
    .await
    .expect("a picture from B");

    // View: a takeover is refused on B.
    mesh.b
        .host
        .settings_store()
        .update(|s| s.remote_live_access.desktop = LiveAccessMode::View)
        .unwrap();
    send(&mut ws, json!({"type":"live_view_take_control","reqId":"take","clientRequestId":"take-k","threadId":id,"machine":remote(),"surface":"desktop"})).await;
    let take = command_result(&mut ws, "take").await;
    assert_eq!(take["ok"], false, "{take}");
    assert_eq!(take["error"]["reason"], "live_access_view_only", "{take}");

    // Off: the running picture ends and a new one is refused.
    mesh.b
        .host
        .settings_store()
        .update(|s| s.remote_live_access.desktop = LiveAccessMode::Off)
        .unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = receive(&mut ws).await;
            if frame["subId"] == "pf" && frame["type"] == "error" {
                return frame;
            }
        }
    })
    .await
    .expect("the picture ends on A");
    assert!(ended.to_string().contains("live_access_off"), "{ended}");
    let after = tokio::time::timeout(Duration::from_millis(1500), async {
        loop {
            let frame = receive(&mut ws).await;
            if frame["type"] == "preview_frame"
                && frame["subId"] == "pf"
                && frame["event"]["type"] == "frame"
            {
                return frame;
            }
        }
    })
    .await;
    assert!(after.is_err(), "no picture after off: {after:?}");
    send(&mut ws, subscribe("pf-2")).await;
    let refused = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = receive(&mut ws).await;
            assert!(
                !(frame["type"] == "preview_frame" && frame["event"]["type"] == "frame"),
                "a picture while off: {frame}"
            );
            if frame["subId"] == "pf-2"
                && (frame["type"] == "error" || frame["event"]["type"] == "unavailable")
            {
                return frame;
            }
        }
    })
    .await
    .expect("refused while off");
    assert!(refused.to_string().contains("live_access_off"), "{refused}");
    drop(ws);
    mesh.close().await;
}
