//! Real Pen 2 routers for UI starts and remote draft transfers.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    AttachmentImageMimeType, AttachmentUploadRequest, ChatAttachment, ClientFrame, LogEvent,
    MachineRef, ModelSelection, ProjectId, RuntimeMode, ThreadId, ThreadKind,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::mcp::remote_dispatch::{
    OpenedPeerStream, PeerDialer, RemoteDialError, UiStartRequest,
};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{Peer, PeerAccess, PeerIo, peer_io, peer_router, serve_peers};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

pub type PeerAccept = mpsc::Sender<(PeerIo, Peer)>;

pub struct Node {
    pub dir: tempfile::TempDir,
    pub host: Host,
    pub fake: FakeEngine,
    pub access: Arc<PeerAccess>,
    pub streams: PeerAccept,
    _server: tokio::task::JoinHandle<()>,
}

pub fn peer(id: &str) -> Peer {
    Peer {
        node_id: id.into(),
        name: id.into(),
    }
}

pub fn access(id: &str, members: &[&str]) -> Arc<PeerAccess> {
    let access = PeerAccess::new(id);
    access.set_members(members.iter().copied().map(str::to_owned).collect());
    access
}

pub fn machine(node_id: &str) -> MachineRef {
    serde_json::from_value(serde_json::json!({"nodeId": node_id, "name": node_id})).unwrap()
}

pub fn test_model() -> ModelSelection {
    ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-6.1-terra".into(),
        options: None,
    }
}

pub enum Profile {
    Ui { publish_machine: bool },
    Attachments { clock: Option<Arc<AtomicU64>> },
}

pub async fn open_node(
    dir: tempfile::TempDir,
    node_id: &str,
    members: &[&str],
    profile: Profile,
) -> Node {
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        .with_peer_tools(Arc::new(goat2_host_mcp_dispatch::McpDispatch))
        .with_ws_remote(Arc::new(goat2_host_ws::WsRemoteDispatch));

    opts.memory_sample = Duration::from_secs(3600);
    opts.child_coalesce = Duration::from_millis(10);
    opts.collect_window = Duration::from_millis(10);
    let (store, _) = LaneAStore::open(&path).unwrap();

    let (fake, stall, publish_machine) = match profile {
        Profile::Ui { publish_machine } => {
            opts.plan_mode_enabled = true;
            let stall = StallRecorder::open(&path).unwrap();
            (
                FakeEngine::new(FakeScript::default()),
                stall,
                publish_machine,
            )
        }
        Profile::Attachments { clock } => {
            if let Some(clock) = clock {
                opts.upload_clock = Some(Arc::new(move || clock.load(Ordering::SeqCst)));
            }
            let fake = FakeEngine::new(FakeScript {
                auto_finish: true,
                turn_ms: 10,
                ..FakeScript::default()
            });
            (fake, StallRecorder::open(&path).unwrap(), true)
        }
    };
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    if publish_machine {
        host.set_machine(machine(node_id));
    }
    host.start(&[]).await.unwrap();
    let access = access(node_id, members);
    let (streams, rx) = mpsc::channel(32);
    let router = peer_router(Arc::new(host.clone()), access.clone(), WsOptions::default());
    Node {
        dir,
        host,
        fake,
        access,
        streams,
        _server: tokio::spawn(serve_peers(rx, router)),
    }
}

pub async fn attachment_node(
    node_id: &str,
    members: &[&str],
    clock: Option<Arc<AtomicU64>>,
) -> Node {
    open_node(
        tempfile::tempdir().unwrap(),
        node_id,
        members,
        Profile::Attachments { clock },
    )
    .await
}

pub enum Route {
    UiStart,
    AttachmentStart,
    AttachmentSend,
}

/// The advertised target can differ from the identity returned by its router.
pub struct Loopback {
    caller: Peer,
    target: String,
    route: Route,
    streams: Mutex<Option<PeerAccept>>,
    dialed: Mutex<Vec<String>>,
}

impl Loopback {
    pub fn new(caller: &str, target: &str, route: Route) -> Arc<Self> {
        Arc::new(Self {
            caller: peer(caller),
            target: target.into(),
            route,
            streams: Mutex::new(None),
            dialed: Mutex::new(Vec::new()),
        })
    }

    pub fn register(&self, node: &Node) {
        *self.streams.lock().unwrap() = Some(node.streams.clone());
    }

    pub fn dialed_hosts(&self) -> Vec<String> {
        self.dialed.lock().unwrap().clone()
    }
}

#[async_trait]
impl PeerDialer for Loopback {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        if matches!(self.route, Route::AttachmentSend) {
            return None;
        }
        (device_id == self.target && self.streams.lock().unwrap().is_some())
            .then(|| self.target.clone())
    }

    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let expect_device = match self.route {
            Route::UiStart => {
                self.dialed.lock().unwrap().push(host.into());
                None
            }
            Route::AttachmentStart | Route::AttachmentSend => Some(self.target.clone()),
        };
        let tx = self
            .streams
            .lock()
            .unwrap()
            .clone()
            .filter(|_| host == self.target)
            .ok_or_else(|| RemoteDialError::UnknownPeer(host.into()))?;
        let (client, server) = tokio::io::duplex(1 << 16);
        tx.send((peer_io(Vec::new(), server), self.caller.clone()))
            .await
            .map_err(|_| RemoteDialError::Unreachable(format!("peer '{host}' closed")))?;
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: self.target.clone(),
            peer_name: host.into(),
            expect_device,
        })
    }
}

pub fn connect_start(sender: &Node, owner: &Node) {
    let dialer = Loopback::new("peer-b", "peer-a", Route::AttachmentStart);
    dialer.register(owner);
    sender.host.set_peer_dialer(dialer);
}

pub fn legacy_peer(
    host: &Host,
    name: Option<&'static str>,
    capabilities: &[&str],
) -> Arc<AtomicBool> {
    let sent_rpc = Arc::new(AtomicBool::new(false));
    host.set_peer_dialer(Arc::new(LegacyPeerDialer {
        sent_rpc: sent_rpc.clone(),
        name,
        capabilities: capabilities.iter().copied().map(str::to_owned).collect(),
    }));
    sent_rpc
}

struct LegacyPeerDialer {
    name: Option<&'static str>,
    sent_rpc: Arc<AtomicBool>,
    capabilities: Vec<String>,
}

#[async_trait]
impl PeerDialer for LegacyPeerDialer {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        Some(device_id.to_owned())
    }

    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (client, server) = tokio::io::duplex(65536);
        let (device, sent_rpc, capabilities) = (
            host.to_owned(),
            self.sent_rpc.clone(),
            self.capabilities.clone(),
        );
        let name = self.name;
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = goat2_contracts::HostFrame::MeshHello {
                hello: goat2_contracts::MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities,
                    host_version: "old".into(),
                },
                machine: match name {
                    Some(name) => MachineRef {
                        node_id: device,
                        name: name.into(),
                    },
                    None => machine(&device),
                },
            };
            let txt = serde_json::to_string(&hello).unwrap();
            ws.send(Message::Text(txt.into())).await.unwrap();
            if matches!(ws.next().await, Some(Ok(Message::Text(_)))) {
                sent_rpc.store(true, Ordering::SeqCst);
            }
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: host.into(),
            peer_name: host.into(),
            expect_device: None,
        })
    }
}

async fn draft(
    host: &Host,
    key: &str,
    request: AttachmentUploadRequest,
    bytes: &[u8],
) -> ChatAttachment {
    let url = host
        .command(ClientFrame::CreateAttachmentUploadUrl {
            req_id: key.into(),
            client_request_id: key.into(),
            thread_id: None,
            attachment: request,
        })
        .await
        .unwrap()
        .attachment_upload
        .unwrap();
    let token = url
        .relative_url
        .strip_prefix("/api/attachments/upload/")
        .unwrap()
        .to_owned();
    host.attachment_uploads()
        .put(
            token,
            Some(bytes.len() as u64),
            axum::body::Body::from(bytes.to_vec()),
        )
        .await
        .unwrap()
}

pub async fn draft_image(host: &Host, key: &str, name: &str, bytes: &[u8]) -> ChatAttachment {
    let request = AttachmentUploadRequest::Image {
        name: name.into(),
        mime_type: AttachmentImageMimeType::Png,
        size_bytes: bytes.len() as u64,
    };
    draft(host, key, request, bytes).await
}

pub async fn draft_file(
    host: &Host,
    key: &str,
    name: &str,
    mime_type: &str,
    bytes: &[u8],
) -> ChatAttachment {
    let request = AttachmentUploadRequest::File {
        name: name.into(),
        mime_type: mime_type.into(),
        size_bytes: bytes.len() as u64,
    };
    draft(host, key, request, bytes).await
}

pub async fn draft_text(host: &Host, key: &str, name: &str, bytes: &[u8]) -> ChatAttachment {
    draft_file(host, key, name, "text/plain", bytes).await
}

pub fn attachment_start(
    req_id: &str,
    key: &str,
    title: &str,
    text: Option<&str>,
    attachments: Vec<ChatAttachment>,
    project_id: Option<ProjectId>,
) -> ClientFrame {
    ClientFrame::StartThread {
        additional_workspace_roots: None,
        req_id: req_id.into(),
        client_request_id: key.into(),
        kind: ThreadKind::User,
        title: Some(title.into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        machine: Some(machine("peer-a")),
        model_selection: Some(test_model()),
        runtime_mode: Some(RuntimeMode::Auto),
        interaction_mode: None,
        cwd: Some("/tmp".into()),
        text: text.map(str::to_owned),
        attachments: Some(attachments),
        context_records: None,
        mode: None,
        workspace_strategy: None,
        project_id,
    }
}

pub fn direct_ui_start(
    key: &str,
    title: &str,
    text: &str,
    attachments: Option<Vec<ChatAttachment>>,
) -> UiStartRequest {
    UiStartRequest {
        client_request_id: key.into(),
        title: Some(title.into()),
        model_selection: test_model(),
        runtime_mode: Some(RuntimeMode::Auto),
        interaction_mode: None,
        cwd: Some("/tmp".into()),
        text: Some(text.into()),
        project_id: None,
        workspace_strategy: None,
        attachments,
    }
}

pub fn accepted_inputs(host: &Host, thread_id: &ThreadId) -> Vec<(String, Vec<ChatAttachment>)> {
    host.store()
        .read_after(thread_id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(input) => Some((input.text, input.attachments)),
            _ => None,
        })
        .collect()
}
