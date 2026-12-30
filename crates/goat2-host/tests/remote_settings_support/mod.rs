//! Two-host harness shared by the remote settings tests: host A (the person's window) reaches
//! host B over an in-memory Pen 2 link (`PeerRpcBody::UiSettings`, `/mesh/panel_stream`).
#![allow(dead_code)]
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{HostFrame, HostSettings, MachineRef, MeshHello};
use goat2_host::api::{Command, CommandReply, WsHost};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::FakeEngine;
use goat2_host::mcp::remote_dispatch::{
    OpenedPeerStream, PeerDialer, PeerRpcRequest, PeerRpcResponse, RemoteDialError,
};
use goat2_host::providers::ProviderList;
use goat2_host::ws::peer::{MESH_CAP_REMOTE_DISPATCH, Peer, PeerAccess, PeerRole, peer_io};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;

#[path = "../support/remote_pair.rs"]
pub mod remote_pair;
pub use remote_pair::{UiSocket, read_until, remote_machine, send_json};
pub type LoopbackDialer = remote_pair::LoopbackDialer;

pub struct BoundHost {
    pub host: Host,
    pub binding: Mutex<Option<String>>,
}

#[async_trait]
impl WsHost for BoundHost {
    remote_pair::host_views!();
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
    fn peer_device_id(&self, node: &str) -> Option<String> {
        if node == "node-a" {
            self.binding.lock().unwrap().clone()
        } else {
            None
        }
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
    let remote_pair::TestHost { host, fake, dir } =
        remote_pair::open_host_in(dir, device, name, |opts| {
            opts.bot_runtime = Some(goat2_host::bot::runtime::BotService::FACTORY);
            configure(opts);
        })
        .await;
    TestHost {
        host,
        fake,
        _dir: dir,
    }
}

impl AsRef<Host> for TestHost {
    fn as_ref(&self) -> &Host {
        &self.host
    }
}

pub type Mesh = remote_pair::Pair<TestHost>;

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
        Self::link(a, b, bound).await
    }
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
    let (url, server) = remote_pair::serve_ui(Arc::new(host.clone())).await;
    let ws = tokio_tungstenite::connect_async(format!("{url}?token=ui-token"))
        .await
        .unwrap()
        .0;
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

pub fn serve_old_peer(
    server: tokio::io::DuplexStream,
    machine: MachineRef,
    capabilities: Vec<String>,
) {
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
            machine,
        };
        let _ = ws
            .send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
            .await;
        let _ = ws.next().await;
    });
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
        serve_old_peer(
            server,
            serde_json::from_value(remote_machine()).unwrap(),
            capabilities,
        );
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
