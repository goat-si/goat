//! Two-host harness shared by the remote settings tests: host A (the person's window) reaches
//! host B over an in-memory Pen 2 link (`PeerRpcBody::UiSettings`, `/mesh/panel_stream`).
#![allow(dead_code)]
use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{HostFrame, HostSettings, MachineRef, MeshHello, TurnItem};
use goat2_host::api::{
    BotProfile, CardUpdate, Command, CommandReply, StreamingItem, ThreadLive, WsHost,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::mcp::remote_dispatch::{
    OpenedPeerStream, PeerDialer, PeerRpcRequest, PeerRpcResponse, RemoteDialError,
};
use goat2_host::providers::ProviderList;
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};
use goat2_host::ws::peer::{
    MESH_CAP_REMOTE_DISPATCH, Peer, PeerAccess, PeerIo, PeerRole, peer_io, peer_router, serve_peers,
};
use goat2_host::ws::{WsOptions, router};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, watch};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

pub type UiSocket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

pub struct BoundHost {
    pub host: Host,
    pub binding: Mutex<Option<String>>,
}

#[async_trait]
impl WsHost for BoundHost {
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
        WsHost::watch_attention(&self.host)
    }

    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
        WsHost::watch_host_status(&self.host)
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

    fn ui_token(&self) -> String {
        self.host.ui_token()
    }
    fn store(&self) -> Arc<dyn ThreadStore> {
        self.host.store().clone()
    }
    fn bots(&self) -> Vec<BotProfile> {
        self.host.bots()
    }
    fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
        self.host.watch_cards()
    }
    fn watch_thread(
        &self,
        id: &goat2_contracts::ThreadId,
    ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
        self.host.watch_thread(id)
    }
    fn live_streams(&self, id: &goat2_contracts::ThreadId, streams: &[u64]) -> HashSet<u64> {
        WsHost::live_streams(&self.host, id, streams)
    }
    fn running_items(&self, id: &goat2_contracts::ThreadId) -> Vec<Arc<TurnItem>> {
        self.host.running_items(id)
    }
    fn item_is_running(&self, id: &goat2_contracts::ThreadId, item: &Arc<TurnItem>) -> bool {
        self.host.item_is_running(id, item)
    }
    async fn command(&self, command: Command) -> CommandReply {
        self.host.command(command).await
    }
    fn board(&self) -> Option<Arc<goat2_host_ports::board::HostBoardRuntime>> {
        WsHost::board(&self.host)
    }
    fn board_partition(
        &self,
        thread: &goat2_contracts::ThreadId,
    ) -> Option<goat2_contracts::BoardTrustPartition> {
        WsHost::board_partition(&self.host, thread)
    }
    async fn begin_board_write(
        &self,
        board: &goat2_contracts::BoardId,
    ) -> Result<Option<Box<dyn Send + Sync>>, String> {
        WsHost::begin_board_write(&self.host, board).await
    }
    fn this_machine(&self) -> Option<MachineRef> {
        self.host.this_machine()
    }
    fn peer_device_id(&self, node: &str) -> Option<String> {
        if node == "node-a" {
            self.binding.lock().unwrap().clone()
        } else {
            None
        }
    }
    fn watch_settings(&self) -> watch::Receiver<HostSettings> {
        WsHost::watch_settings(&self.host)
    }
    /// Mac B enforces remote live access as the real host does (its `/mesh/rpc` hello then
    /// advertises `live_access/1` and Remote Phone Use).
    fn live_access(&self) -> Option<goat2_host_kit::live_access::LiveAccessFence> {
        WsHost::live_access(&self.host)
    }
    fn watch_providers(&self) -> watch::Receiver<ProviderList> {
        WsHost::watch_providers(&self.host)
    }
    fn current_providers(&self) -> ProviderList {
        WsHost::current_providers(&self.host)
    }
    fn provider_handoff(&self) -> bool {
        WsHost::provider_handoff(&self.host)
    }
    async fn handle_peer_rpc(&self, peer: &Peer, request: PeerRpcRequest) -> PeerRpcResponse {
        WsHost::handle_peer_rpc(&self.host, peer, request).await
    }
    async fn handle_peer_rpc_with_access(
        &self,
        peer: &Peer,
        request: PeerRpcRequest,
        access: &Arc<PeerAccess>,
    ) -> PeerRpcResponse {
        WsHost::handle_peer_rpc_with_access(&self.host, peer, request, access).await
    }
}

pub struct LoopbackDialer {
    pub streams: mpsc::Sender<(PeerIo, Peer)>,
    pub expected_device: Mutex<Option<String>>,
    pub online: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl PeerDialer for LoopbackDialer {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        if device_id == "device-b" && self.online.load(std::sync::atomic::Ordering::SeqCst) {
            Some("node-b".to_owned())
        } else {
            None
        }
    }

    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        if (host != "device-b" && host != "node-b")
            || !self.online.load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(RemoteDialError::UnknownPeer(host.to_owned()));
        }
        let (client, server) = tokio::io::duplex(1 << 16);
        self.streams
            .send((
                peer_io(Vec::new(), server),
                Peer {
                    node_id: "node-a".into(),
                    name: "Mac A".into(),
                },
            ))
            .await
            .map_err(|_| RemoteDialError::Unreachable("peer closed".into()))?;
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: "node-b".into(),
            peer_name: "Mac B".into(),
            expect_device: self.expected_device.lock().unwrap().clone(),
        })
    }
}

pub struct TestHost {
    pub host: Host,
    pub fake: FakeEngine,
    _dir: tempfile::TempDir,
}

impl TestHost {
    /// This host's data dir (its `skills` folder, settings and secret store).
    pub fn data_dir(&self) -> &std::path::Path {
        self._dir.path()
    }

    /// Stops this host and opens a new one on the same data dir.
    pub async fn restart(self, device: &str, name: &str) -> TestHost {
        self.restart_configured(device, name, |_| {}).await
    }

    /// [Self::restart] with host options, which do not carry over.
    pub async fn restart_configured(
        self,
        device: &str,
        name: &str,
        configure: impl FnOnce(&mut HostOptions),
    ) -> TestHost {
        let TestHost { host, fake, _dir } = self;
        host.shutdown().await;
        drop((host, fake));
        open_test_host_in(_dir, device, name, configure).await
    }
}

pub async fn open_test_host(device: &str, name: &str) -> TestHost {
    open_test_host_with(device, name, None).await
}

/// [open_test_host] with this host's forge setup (e.g. a GitHub App against a loopback fake GitHub).
#[allow(dead_code)] // reason: only some test binaries that include this module give a host a forge setup
pub async fn open_test_host_with(
    device: &str,
    name: &str,
    forge: Option<goat2_host::forge::host::ForgeHostConfig>,
) -> TestHost {
    open_test_host_configured(device, name, |opts| opts.forge = forge).await
}

/// [open_test_host] with any host options set first (a forge setup, a computer-use desk).
pub async fn open_test_host_configured(
    device: &str,
    name: &str,
    configure: impl FnOnce(&mut HostOptions),
) -> TestHost {
    open_test_host_in(tempfile::tempdir().unwrap(), device, name, configure).await
}

async fn open_test_host_in(
    dir: tempfile::TempDir,
    device: &str,
    name: &str,
    configure: impl FnOnce(&mut HostOptions),
) -> TestHost {
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
        .with_ws_remote(std::sync::Arc::new(goat2_host_ws::WsRemoteDispatch));
    opts.bot_runtime = Some(goat2_host::bot::runtime::BotService::FACTORY);
    opts.memory_sample = Duration::from_secs(3600);
    configure(&mut opts);
    let store = LaneAStore::open(&path).unwrap().0;
    let fake = FakeEngine::new(FakeScript::default());
    fake.set_probe(Ok(serde_json::from_value(json!({
        "installed": true,
        "version": "1.0.0",
        "status": "ready",
        "auth": { "status": "authenticated", "type": "chatgpt" },
        "models": [],
        "checkedAt": "2026-12-04T00:00:00Z"
    }))
    .unwrap()));
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    host.set_machine(serde_json::from_value(json!({"nodeId": device, "name": name})).unwrap());
    host.start(&[]).await.unwrap();
    TestHost {
        host,
        fake,
        _dir: dir,
    }
}

pub struct Mesh {
    pub a: TestHost,
    pub b: TestHost,
    pub access: Arc<PeerAccess>,
    pub dialer: Arc<LoopbackDialer>,
    pub peer_server: tokio::task::JoinHandle<()>,
    pub ui_server: tokio::task::JoinHandle<()>,
    pub url: String,
}

impl Mesh {
    pub async fn new() -> Self {
        Self::with_b_forge(None).await
    }

    /// A mesh whose Mac B has this forge setup (Mac A has none).
    pub async fn with_b_forge(forge: Option<goat2_host::forge::host::ForgeHostConfig>) -> Self {
        Self::with_b_options(|opts| opts.forge = forge).await
    }

    /// A mesh whose Mac B has these host options (Mac A has the defaults).
    pub async fn with_b_options(configure: impl FnOnce(&mut HostOptions)) -> Self {
        let a = open_test_host("device-a", "Mac A").await;
        let b = open_test_host_configured("device-b", "Mac B", configure).await;
        let bound = Arc::new(BoundHost {
            host: b.host.clone(),
            binding: Mutex::new(Some("device-a".into())),
        });
        let access = PeerAccess::new("node-b");
        access.set_members(
            ["node-a".to_string(), "node-b".to_string()]
                .into_iter()
                .collect::<BTreeSet<_>>(),
        );
        let (streams, rx) = mpsc::channel(64);
        let peer_server = tokio::spawn(serve_peers(
            rx,
            peer_router(bound.clone(), access.clone(), WsOptions::default()),
        ));
        let dialer = Arc::new(LoopbackDialer {
            streams,
            expected_device: Mutex::new(Some("device-b".into())),
            online: std::sync::atomic::AtomicBool::new(true),
        });
        a.host.set_peer_dialer(dialer.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let app = router(Arc::new(a.host.clone()));
        let ui_server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            a,
            b,
            access,
            dialer,
            peer_server,
            ui_server,
            url,
        }
    }

    pub async fn connect(&self) -> UiSocket {
        tokio_tungstenite::connect_async(format!("{}?token=ui-token", self.url))
            .await
            .unwrap()
            .0
    }

    pub async fn close(self) {
        self.a.host.shutdown().await;
        self.b.host.shutdown().await;
        self.peer_server.abort();
        self.ui_server.abort();
    }
}

pub fn remote_machine() -> Value {
    json!({"nodeId": "device-b", "name": "Mac B"})
}

pub const NARROW_ROLES: [(&str, PeerRole); 3] = [
    ("worker", PeerRole::Worker),
    ("voter", PeerRole::Voter),
    ("phone", PeerRole::Phone),
];

#[track_caller]
pub fn assert_local_ui_only(raw: Value) {
    use goat2_host::ws::phone::{PhoneFramePolicy, phone_frame_policy};

    let frame: goat2_contracts::ClientFrame = serde_json::from_value(raw).unwrap();
    assert_eq!(phone_frame_policy(&frame), PhoneFramePolicy::LocalUiOnly);
}

pub fn settings_of(host: &Host) -> HostSettings {
    WsHost::watch_settings(host).borrow().clone()
}

/// Search the host's settings, credential stores, logs and event store.
pub fn tree_contains(dir: &std::path::Path, needle: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => tree_contains(&path, needle),
            Ok(t) if t.is_file() => std::fs::read(&path)
                .map(|bytes| bytes.windows(needle.len()).any(|w| w == needle.as_bytes()))
                .unwrap_or(false),
            _ => false,
        }
    })
}

pub async fn connect_ui(host: &Host) -> (UiSocket, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app_router = router(Arc::new(host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app_router).await.unwrap() });
    let ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    (ws, server)
}

pub async fn subscribe_host_status(ws: &mut UiSocket) -> Value {
    send_json(ws, json!({"type": "subscribe_host_status", "subId": "hs"})).await;
    read_until(ws, |v| v["type"] == "host_status" && v["subId"] == "hs").await
}

pub async fn command(ws: &mut UiSocket, req_id: &str, mut frame: Value) -> Value {
    frame["reqId"] = json!(req_id);
    send_json(ws, frame).await;
    read_until(ws, |v| {
        v["type"] == "command_result" && v["reqId"] == req_id
    })
    .await
}

pub async fn send_json(ws: &mut UiSocket, frame: Value) {
    ws.send(Message::Text(frame.to_string().into()))
        .await
        .unwrap();
}

pub async fn read_until(ws: &mut UiSocket, pred: impl Fn(&Value) -> bool) -> Value {
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let value: Value = serde_json::from_str(&text).unwrap();
            if pred(&value) {
                return value;
            }
        }
        panic!("socket closed before matching frame");
    })
    .await
    .expect("timed out waiting for frame")
}

pub struct DropAfterReceiveDialer;

/// A target that advertises exactly `capabilities` in its hello, reads one request and drops (an
/// older GOAT 2 that knows some of the surfaces only).
pub struct CapsDialer(pub Vec<&'static str>);

#[async_trait]
impl PeerDialer for CapsDialer {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        if host != "device-b" {
            return Err(RemoteDialError::UnknownPeer(host.to_owned()));
        }
        let (client, server) = tokio::io::duplex(1 << 16);
        let capabilities = self.0.iter().map(|c| (*c).to_owned()).collect();
        tokio::spawn(async move {
            let Ok(mut ws) = tokio_tungstenite::accept_async(server).await else {
                return;
            };
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities,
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

#[async_trait]
impl PeerDialer for DropAfterReceiveDialer {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        CapsDialer(vec![
            "cards",
            MESH_CAP_REMOTE_DISPATCH,
            goat2_host::ws::peer::MESH_CAP_UI_REMOTE_SETTINGS,
        ])
        .open_rpc_stream(host)
        .await
    }
}
