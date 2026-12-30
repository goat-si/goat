//! Two real hosts connected over the peer router with a suite-specific bound host.
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_host::api::{Command, CommandReply, WsHost};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::mcp::remote_dispatch::{
    OpenedPeerStream, PeerDialer, PeerRpcRequest, PeerRpcResponse, RemoteDialError,
};
use goat2_host::providers::ProviderList;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::peer::{Peer, PeerAccess, PeerIo, peer_io, peer_router, serve_peers};
use goat2_host::ws::{WsOptions, router};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

pub type UiSocket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

struct BoundHost {
    host: Host,
    binding: Mutex<Option<String>>,
}

// These wrappers all read from the real host. Peer binding, RPCs and the
// additional services exposed to the peer stay explicit in each fixture.
macro_rules! host_views {
    () => {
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
        fn store(&self) -> std::sync::Arc<dyn goat2_host::store::ThreadStore> {
            self.host.store().clone()
        }
        fn bots(&self) -> Vec<goat2_host::api::BotProfile> {
            self.host.bots()
        }
        fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<goat2_host::api::CardUpdate> {
            self.host.watch_cards()
        }
        fn watch_thread(
            &self,
            id: &goat2_contracts::ThreadId,
        ) -> (
            tokio::sync::broadcast::Receiver<goat2_host::api::ThreadLive>,
            Vec<goat2_host::api::StreamingItem>,
        ) {
            self.host.watch_thread(id)
        }
        fn live_streams(
            &self,
            id: &goat2_contracts::ThreadId,
            streams: &[u64],
        ) -> std::collections::HashSet<u64> {
            WsHost::live_streams(&self.host, id, streams)
        }
        fn running_items(
            &self,
            id: &goat2_contracts::ThreadId,
        ) -> Vec<std::sync::Arc<goat2_contracts::TurnItem>> {
            self.host.running_items(id)
        }
        fn item_is_running(
            &self,
            id: &goat2_contracts::ThreadId,
            item: &std::sync::Arc<goat2_contracts::TurnItem>,
        ) -> bool {
            self.host.item_is_running(id, item)
        }
        fn this_machine(&self) -> Option<goat2_contracts::MachineRef> {
            self.host.this_machine()
        }
        fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
            WsHost::watch_settings(&self.host)
        }
    };
}
pub(crate) use host_views;

#[async_trait]
impl WsHost for BoundHost {
    self::host_views!();
    async fn command(&self, command: Command) -> CommandReply {
        self.host.command(command).await
    }
    fn peer_device_id(&self, node: &str) -> Option<String> {
        if node == "node-a" {
            self.binding.lock().unwrap().clone()
        } else {
            None
        }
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

pub fn scripted_stream(client: tokio::io::DuplexStream, peer: &str) -> OpenedPeerStream {
    OpenedPeerStream {
        stream: peer_io(Vec::new(), client),
        peer_node_id: peer.into(),
        peer_name: peer.into(),
        expect_device: Some(peer.into()),
    }
}

pub async fn accept_peer(
    server: tokio::io::DuplexStream,
    node: &str,
    name: &str,
    version: &str,
    capabilities: Vec<String>,
) -> tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream> {
    use goat2_contracts::{HostFrame, MeshHello};

    let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
    let hello = HostFrame::MeshHello {
        hello: MeshHello {
            protocol_version: 1,
            min_protocol_version: 1,
            capabilities,
            host_version: version.into(),
        },
        machine: goat2_contracts::MachineRef {
            node_id: node.into(),
            name: name.into(),
        },
    };
    ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
        .await
        .unwrap();
    ws
}

/// Advertise exactly the protocol supported by the simulated peer. Older peers
/// count any unexpected request. A lost reply requires one request to arrive.
pub enum ReplyPeer {
    Count {
        peer: &'static str,
        capabilities: &'static [&'static str],
        frames: Arc<std::sync::atomic::AtomicUsize>,
        closed: Option<Arc<std::sync::atomic::AtomicBool>>,
    },
    DropAfterRequest(&'static [&'static str]),
}

#[async_trait]
impl PeerDialer for ReplyPeer {
    async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        use std::sync::atomic::Ordering::SeqCst;

        let (peer, caps, count) = match self {
            Self::Count {
                peer,
                capabilities,
                frames,
                closed,
            } => (*peer, *capabilities, Some((frames.clone(), closed.clone()))),
            Self::DropAfterRequest(caps) => ("peer-b", *caps, None),
        };
        let (client, server) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let mut ws = accept_peer(
                server,
                peer,
                peer,
                "test",
                caps.iter().map(|&cap| cap.into()).collect(),
            )
            .await;
            if let Some((frames, closed)) = count {
                while let Some(Ok(message)) = ws.next().await {
                    if matches!(message, Message::Text(_)) {
                        frames.fetch_add(1, SeqCst);
                    }
                }
                if let Some(closed) = closed {
                    closed.store(true, SeqCst);
                }
            } else {
                assert!(matches!(ws.next().await, Some(Ok(Message::Text(_)))));
            }
        });
        Ok(scripted_stream(client, peer))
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

#[derive(Clone, Copy)]
pub enum Suite {
    Providers,
    Storage,
}

pub struct TestHost {
    pub host: Host,
    pub fake: FakeEngine,
    pub dir: tempfile::TempDir,
}

pub async fn open_test_host(device: &str, name: &str, suite: Suite) -> TestHost {
    open_host_in(tempfile::tempdir().unwrap(), device, name, |opts| {
        if matches!(suite, Suite::Storage) {
            opts.worktree_runtime = Some(Arc::new(goat2_host::worktree::WorktreeRuntimeDispatch));
        }
    })
    .await
}

pub async fn open_host_in(
    dir: tempfile::TempDir,
    device: &str,
    name: &str,
    configure: impl FnOnce(&mut HostOptions),
) -> TestHost {
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
        .with_ws_remote(std::sync::Arc::new(goat2_host_ws::WsRemoteDispatch));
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
    TestHost { host, fake, dir }
}

pub async fn serve_ui(host: Arc<dyn WsHost>) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let app = router(host);
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, server)
}

pub struct Pair<T> {
    pub a: T,
    pub b: T,
    pub access: Arc<PeerAccess>,
    pub dialer: Arc<LoopbackDialer>,
    pub peer_server: tokio::task::JoinHandle<()>,
    pub ui_server: tokio::task::JoinHandle<()>,
    pub url: String,
}

impl<T: AsRef<Host>> Pair<T> {
    pub async fn link(a: T, b: T, bound: Arc<dyn WsHost>) -> Self {
        let access = PeerAccess::new("node-b");
        access.set_members(
            ["node-a".to_string(), "node-b".to_string()]
                .into_iter()
                .collect::<BTreeSet<_>>(),
        );
        let (streams, rx) = mpsc::channel(64);
        let peer_server = tokio::spawn(serve_peers(
            rx,
            peer_router(bound, access.clone(), WsOptions::default()),
        ));
        let dialer = Arc::new(LoopbackDialer {
            streams,
            expected_device: Mutex::new(Some("device-b".into())),
            online: std::sync::atomic::AtomicBool::new(true),
        });
        a.as_ref().set_peer_dialer(dialer.clone());
        let (url, ui_server) = serve_ui(Arc::new(a.as_ref().clone())).await;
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
        self.a.as_ref().shutdown().await;
        self.b.as_ref().shutdown().await;
        self.peer_server.abort();
        self.ui_server.abort();
    }
}

impl AsRef<Host> for TestHost {
    fn as_ref(&self) -> &Host {
        &self.host
    }
}

pub type Mesh = Pair<TestHost>;

impl Mesh {
    pub async fn new(suite: Suite) -> Self {
        let a = open_test_host("device-a", "Mac A", suite).await;
        let b = open_test_host("device-b", "Mac B", suite).await;
        let bound = Arc::new(BoundHost {
            host: b.host.clone(),
            binding: Mutex::new(Some("device-a".into())),
        });
        Self::link(a, b, bound).await
    }
}

pub fn remote_machine() -> Value {
    json!({"nodeId": "device-b", "name": "Mac B"})
}

pub async fn send_json(ws: &mut UiSocket, frame: Value) {
    ws.send(Message::Text(frame.to_string().into()))
        .await
        .unwrap();
}

pub async fn command_result(ws: &mut UiSocket, id: &str) -> Value {
    read_until(ws, |v| v["type"] == "command_result" && v["reqId"] == id).await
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
