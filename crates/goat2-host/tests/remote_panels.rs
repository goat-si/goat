//! Two-host integration tests for remote-thread Files, terminal, and Git/Version Control panels
//! over authenticated Pen 2 peer RPC (`/mesh/rpc`) and streaming (`/mesh/panel_stream`).

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    ClientFrame, CommandError, EngineConfig, FollowUpMode, HostFrame, MachineRef, MeshHello,
    ModelSelection, RuntimeMode, ThreadCreated, ThreadEnvMode, ThreadId, ThreadKind,
    ThreadWorkspace, TurnItem, WorktreePreparation,
};
use goat2_host::api::{
    BotProfile, CardUpdate, Command, CommandReply, StreamingItem, ThreadLive, WsHost,
};
use goat2_host::checkpoint::CheckpointService;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::files::FilesService;
use goat2_host::forge::host::ForgeHost;
use goat2_host::mcp::remote_dispatch::{
    OpenedPeerStream, PeerDialer, PeerRpcRequest, PeerRpcResponse, RemoteDialError,
};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};
#[cfg(unix)]
use goat2_host::terminal::TerminalConfig;
use goat2_host::terminal::TerminalService;
use goat2_host::ws::peer::{
    Peer, PeerAccess, PeerCapability, PeerIo, PeerRole, peer_io, peer_router, serve_peers,
};
use goat2_host::ws::{WsOptions, router};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

#[cfg(unix)]
use goat2_host::terminal::frame;
#[cfg(unix)]
mod tui {
    pub const LAUNCH_SOCKET: &str = "GOAT2_TERMINAL_LAUNCH_SOCKET";

    #[derive(serde::Deserialize)]
    pub struct Payload {
        pub args: Vec<std::ffi::OsString>,
        pub env: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    }
}
#[cfg(unix)]
#[allow(dead_code)]
#[path = "../../goat2-host-terminal/src/terminal/fake_core.rs"]
mod fake_core;

type UiSocket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

struct BoundHost {
    host: Host,
    binding: Mutex<Option<String>>,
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
    async fn command(&self, command: Command) -> CommandReply {
        self.host.command(command).await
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
    fn files(&self) -> Arc<FilesService> {
        WsHost::files(&self.host)
    }
    fn files_internal_dir(&self) -> Option<std::path::PathBuf> {
        WsHost::files_internal_dir(&self.host)
    }
    fn terminals(&self) -> Option<Arc<TerminalService>> {
        WsHost::terminals(&self.host)
    }
    fn forge(&self) -> Option<Arc<ForgeHost>> {
        WsHost::forge(&self.host)
    }
    fn checkpoints(&self) -> Option<Arc<CheckpointService>> {
        WsHost::checkpoints(&self.host)
    }
    async fn reserve_read(&self, key: &str, args: Value) -> Result<(), CommandError> {
        WsHost::reserve_read(&self.host, key, args).await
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

struct LoopbackDialer {
    streams: mpsc::Sender<(PeerIo, Peer)>,
    expected_device: Mutex<Option<String>>,
    online: std::sync::atomic::AtomicBool,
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

struct TestHost {
    host: Host,
    _dir: tempfile::TempDir,
    #[cfg(unix)]
    core: Option<fake_core::FakeCore>,
}

async fn open_test_host(device: &str, name: &str, with_terminal: bool) -> TestHost {
    open_test_host_with_forge(device, name, with_terminal, None).await
}

async fn open_test_host_with_forge(
    device: &str,
    name: &str,
    with_terminal: bool,
    forge: Option<goat2_host::forge::host::ForgeHostConfig>,
) -> TestHost {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        .with_worktree_runtime(std::sync::Arc::new(
            goat2_host::worktree::WorktreeRuntimeDispatch,
        ))
        .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
        .with_ws_remote(std::sync::Arc::new(goat2_host_ws::WsRemoteDispatch));
    opts.memory_sample = Duration::from_secs(3600);
    opts.forge = forge;
    #[cfg(unix)]
    let core = if with_terminal {
        let c = fake_core::FakeCore::start(vec![]).await;
        opts.terminal_config = Some(TerminalConfig {
            data_dir: path.clone(),
            socket: c.socket.clone(),
            hc_program: None,
            history_lines: 5_000,
            history_bytes: 1 << 20,
        });
        Some(c)
    } else {
        None
    };
    #[cfg(not(unix))]
    let _ = with_terminal;
    let store = LaneAStore::open(&path).unwrap().0;
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    host.set_machine(serde_json::from_value(json!({"nodeId": device, "name": name})).unwrap());
    host.start(&[]).await.unwrap();
    TestHost {
        host,
        _dir: dir,
        #[cfg(unix)]
        core,
    }
}

struct Mesh {
    a: TestHost,
    b: TestHost,
    access: Arc<PeerAccess>,
    dialer: Arc<LoopbackDialer>,
    peer_server: tokio::task::JoinHandle<()>,
    ui_server: tokio::task::JoinHandle<()>,
    url: String,
}

impl Mesh {
    async fn new(with_terminals: bool) -> Self {
        Self::new_with_forge_b(with_terminals, None).await
    }

    async fn new_with_forge_b(
        with_terminals: bool,
        forge_b: Option<goat2_host::forge::host::ForgeHostConfig>,
    ) -> Self {
        let a = open_test_host("device-a", "Mac A", with_terminals).await;
        let b = open_test_host_with_forge("device-b", "Mac B", with_terminals, forge_b).await;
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

fn remote_machine() -> Value {
    json!({"nodeId": "device-b", "name": "Mac B"})
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Test User")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test User")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

async fn start_thread_in(host: &Host, cwd: &Path) -> ThreadId {
    let reply = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            req_id: "start".into(),
            client_request_id: format!("start-{}", cwd.display()),
            kind: ThreadKind::User,
            title: Some("remote panel thread".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "m".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some(cwd.to_str().unwrap().to_owned()),
            project_id: None,
            workspace_strategy: None,
            text: None,
            mode: None,
            attachments: None,
            context_records: None,
            machine: None,
            interaction_mode: None,
        })
        .await
        .unwrap();
    reply.thread_id.unwrap()
}

async fn send_json(ws: &mut UiSocket, frame: Value) {
    ws.send(Message::Text(frame.to_string().into()))
        .await
        .unwrap();
}

async fn read_until(ws: &mut UiSocket, pred: impl Fn(&Value) -> bool) -> Value {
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

#[path = "support/vcs_ready.rs"]
mod vcs_ready;

#[tokio::test]
async fn host_status_advertises_remote_panels_capability() {
    let mesh = Mesh::new(false).await;
    let mut ws = mesh.connect().await;

    send_json(
        &mut ws,
        json!({"type": "subscribe_host_status", "subId": "hs"}),
    )
    .await;
    let frame = read_until(&mut ws, |v| {
        v["type"] == "host_status" && v["subId"] == "hs"
    })
    .await;
    assert_eq!(frame["remotePanels"], true, "{frame}");
    assert_eq!(frame["remoteThreadWorkspace"], true, "{frame}");
    assert_eq!(frame["remoteRemoveWorktree"], true, "{frame}");
    // Lane WC: background cleanup answers and storage_cleanup_run frames.
    assert_eq!(frame["storageCleanupBackground"], true, "{frame}");
    assert_eq!(frame["remoteMergeAndReceipts"], true, "{frame}");
    // backlog P1.md:318: this host keeps checkpoint revert markers (TurnCheckpoint.reverted).
    assert_eq!(frame["checkpointRevertMarkers"], true, "{frame}");
    // Lane goat2_decision_free_text: this host takes a typed answer to a durable decision.
    assert_eq!(frame["decisionFreeText"], true, "{frame}");
    mesh.close().await;
}

#[tokio::test]
async fn remote_files_list_read_write_search_watch_and_offline_refusal() {
    let mesh = Mesh::new(false).await;
    let remote_ws = tempfile::tempdir().unwrap();
    let local_other = tempfile::tempdir().unwrap();
    std::fs::write(remote_ws.path().join("hello.txt"), "from-mac-b\n").unwrap();
    std::fs::write(local_other.path().join("hello.txt"), "from-mac-a\n").unwrap();

    let remote_tid = start_thread_in(&mesh.b.host, remote_ws.path()).await;
    let remote_cwd = remote_ws.path().to_str().unwrap();

    let mut ws = mesh.connect().await;

    // 1. List entries on remote host B
    send_json(
        &mut ws,
        json!({
            "type": "workspace_list_entries",
            "reqId": "r-list",
            "clientRequestId": "c-list",
            "cwd": remote_cwd,
            "directoryPath": "",
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let listed = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "r-list"
    })
    .await;
    assert_eq!(listed["ok"], true, "{listed}");
    let entries = listed["value"]["workspaceListing"]["entries"]
        .as_array()
        .unwrap();
    assert!(entries.iter().any(|e| e["path"] == "hello.txt"), "{listed}");

    // 2. Read file on remote host B
    send_json(
        &mut ws,
        json!({
            "type": "workspace_read_file",
            "reqId": "r-read",
            "clientRequestId": "c-read",
            "cwd": remote_cwd,
            "relativePath": "hello.txt",
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let read = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "r-read"
    })
    .await;
    assert_eq!(read["ok"], true, "{read}");
    assert_eq!(read["value"]["workspaceFile"]["contents"], "from-mac-b\n");
    let version = read["value"]["workspaceFile"]["version"]
        .as_str()
        .unwrap()
        .to_owned();

    // 3. Write file on remote host B (verifies remote file updated, local untouched)
    send_json(
        &mut ws,
        json!({
            "type": "workspace_write_file",
            "reqId": "r-write",
            "clientRequestId": "c-write",
            "cwd": remote_cwd,
            "relativePath": "hello.txt",
            "contents": "edited-from-mac-a\n",
            "expectedVersion": version,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let written = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "r-write"
    })
    .await;
    assert_eq!(written["ok"], true, "{written}");
    assert_eq!(
        std::fs::read_to_string(remote_ws.path().join("hello.txt")).unwrap(),
        "edited-from-mac-a\n"
    );
    assert_eq!(
        std::fs::read_to_string(local_other.path().join("hello.txt")).unwrap(),
        "from-mac-a\n"
    );

    // 4. Search entries & contents on remote host B
    send_json(
        &mut ws,
        json!({
            "type": "workspace_search_entries",
            "reqId": "r-se",
            "clientRequestId": "c-se",
            "input": {"cwd": remote_cwd, "query": "hello", "limit": 20},
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let se = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "r-se"
    })
    .await;
    assert_eq!(se["ok"], true, "{se}");
    assert!(
        se["value"]["workspaceSearchEntries"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["path"] == "hello.txt")
    );

    send_json(
        &mut ws,
        json!({
            "type": "workspace_search_contents",
            "reqId": "r-sc",
            "clientRequestId": "c-sc",
            "input": {"cwd": remote_cwd, "query": "edited-from-mac-a", "limit": 20, "caseSensitive": false, "wholeWord": false, "useRegex": false},
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let sc = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "r-sc"
    })
    .await;
    assert_eq!(sc["ok"], true, "{sc}");
    assert_eq!(
        sc["value"]["workspaceSearchContents"]["matches"][0]["path"],
        "hello.txt"
    );

    // 5. Subscribe workspace watch on remote host B
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_workspace",
            "subId": "sub-ws",
            "cwd": remote_cwd,
            "directories": [""],
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let watching = read_until(&mut ws, |v| {
        v["type"] == "workspace_watching" && v["subId"] == "sub-ws"
    })
    .await;
    assert_eq!(watching["directories"], json!([""]), "{watching}");
    std::fs::write(remote_ws.path().join("added.txt"), "hi\n").unwrap();
    let changed = read_until(&mut ws, |v| {
        v["type"] == "workspace_changed" && v["subId"] == "sub-ws"
    })
    .await;
    assert_eq!(changed["subId"], "sub-ws", "{changed}");
    send_json(&mut ws, json!({"type": "unsubscribe", "subId": "sub-ws"})).await;

    // 6. Confined cwd security check: requesting a folder outside remote_tid's workspace fails closed!
    send_json(
        &mut ws,
        json!({
            "type": "workspace_read_file",
            "reqId": "r-escape",
            "clientRequestId": "c-escape",
            "cwd": local_other.path().to_str().unwrap(),
            "relativePath": "hello.txt",
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let escaped = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "r-escape"
    })
    .await;
    assert_eq!(escaped["ok"], false, "{escaped}");
    assert_eq!(escaped["error"]["reason"], "not_allowed", "{escaped}");

    // 7. Peer offline -> clear refusal naming Mac B, zero local disk touched
    mesh.dialer
        .online
        .store(false, std::sync::atomic::Ordering::SeqCst);
    send_json(
        &mut ws,
        json!({
            "type": "workspace_read_file",
            "reqId": "r-offline",
            "clientRequestId": "c-offline",
            "cwd": remote_cwd,
            "relativePath": "hello.txt",
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let offline = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "r-offline"
    })
    .await;
    assert_eq!(offline["ok"], false, "{offline}");
    assert_eq!(
        offline["error"]["reason"], "remote_unreachable",
        "{offline}"
    );
    assert!(
        offline["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Mac B"),
        "{offline}"
    );

    mesh.close().await;
}

#[cfg(unix)]
#[tokio::test]
async fn remote_terminal_open_stream_input_resize_clear_restart_close_and_ownership() {
    let mesh = Mesh::new(true).await;
    let remote_ws = tempfile::tempdir().unwrap();
    let other_ws = tempfile::tempdir().unwrap();
    let remote_tid = start_thread_in(&mesh.b.host, remote_ws.path()).await;
    let other_tid = start_thread_in(&mesh.b.host, other_ws.path()).await;
    let remote_cwd = remote_ws.path().to_str().unwrap();

    let mut ws = mesh.connect().await;

    // 1. Open terminal on Host B -> Host A FakeCore stays completely empty!
    send_json(
        &mut ws,
        json!({
            "type": "terminal_open",
            "reqId": "t-open",
            "clientRequestId": "tc-open",
            "threadId": remote_tid.as_str(),
            "cwd": remote_cwd,
            "cols": 80,
            "rows": 24,
            "machine": remote_machine()
        }),
    )
    .await;
    let opened = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "t-open"
    })
    .await;
    assert_eq!(opened["ok"], true, "{opened}");
    let term_id = opened["value"]["terminal"]["terminalId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(mesh.a.core.as_ref().unwrap().run_envs().is_empty());
    assert_eq!(mesh.b.core.as_ref().unwrap().run_envs().len(), 1);

    // 2. List terminals on Host B
    send_json(
        &mut ws,
        json!({
            "type": "terminal_list",
            "reqId": "t-list",
            "clientRequestId": "tc-list",
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let listed = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "t-list"
    })
    .await;
    assert_eq!(listed["ok"], true, "{listed}");
    assert_eq!(listed["value"]["terminals"][0]["terminalId"], term_id);

    // 3. Subscribe terminal stream + send input + verify output flows from Host B
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_terminal",
            "subId": "sub-term",
            "terminalId": term_id,
            "cols": 80,
            "rows": 24,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    // Wait for initial PAINT proving FakeCore attached before emitting live bytes.
    let paint = read_until(&mut ws, |v| {
        v["type"] == "terminal_output"
            && v["subId"] == "sub-term"
            && v["data"]
                .as_str()
                .is_some_and(|d| d.contains(&format!("PAINT {term_id}")))
    })
    .await;
    assert_eq!(paint["terminalId"], term_id);

    mesh.b
        .core
        .as_ref()
        .unwrap()
        .emit(&term_id, b"hello from mac b\r\n");
    let output = read_until(&mut ws, |v| {
        v["type"] == "terminal_output"
            && v["subId"] == "sub-term"
            && v["data"]
                .as_str()
                .is_some_and(|d| d.contains("hello from mac b"))
    })
    .await;
    assert_eq!(output["terminalId"], term_id);

    // 4. Send input & resize through open stream -> reaches Host B's FakeCore!
    send_json(
        &mut ws,
        json!({
            "type": "terminal_input",
            "terminalId": term_id,
            "data": "pwd\n",
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    send_json(
        &mut ws,
        json!({
            "type": "terminal_resize",
            "terminalId": term_id,
            "cols": 100,
            "rows": 40,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let typed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let log = mesh.b.core.as_ref().unwrap().log();
            let has_input = log
                .iter()
                .any(|entry| entry == &format!("input {term_id} pwd\n"));
            let has_resize = log
                .iter()
                .any(|entry| entry == &format!("resize {term_id} 100x40"));
            if has_input && has_resize {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("remote terminal input/resize never reached Host B");
    assert!(typed);

    // 5. Cross-thread terminal ownership check: other_tid cannot close or restart remote_tid's terminal!
    send_json(
        &mut ws,
        json!({
            "type": "terminal_close",
            "reqId": "t-wrong-owner",
            "clientRequestId": "tc-wrong-owner",
            "terminalId": term_id,
            "threadId": other_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let refused = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "t-wrong-owner"
    })
    .await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["error"]["reason"], "not_allowed", "{refused}");

    send_json(
        &mut ws,
        json!({
            "type": "terminal_restart",
            "reqId": "t-restart-wrong-owner",
            "clientRequestId": "tc-restart-wrong-owner",
            "terminalId": term_id,
            "cols": 80,
            "rows": 24,
            "threadId": other_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let refused_restart = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "t-restart-wrong-owner"
    })
    .await;
    assert_eq!(refused_restart["ok"], false, "{refused_restart}");
    assert_eq!(
        refused_restart["error"]["reason"], "not_allowed",
        "{refused_restart}"
    );

    // 6. Clear, restart, then close restarted terminal on Host B
    send_json(
        &mut ws,
        json!({
            "type": "terminal_clear",
            "reqId": "t-clear",
            "clientRequestId": "tc-clear",
            "terminalId": term_id,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let cleared = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "t-clear"
    })
    .await;
    assert_eq!(cleared["ok"], true, "{cleared}");

    send_json(
        &mut ws,
        json!({
            "type": "terminal_restart",
            "reqId": "t-restart",
            "clientRequestId": "tc-restart",
            "terminalId": term_id,
            "cols": 90,
            "rows": 30,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let restarted = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "t-restart"
    })
    .await;
    assert_eq!(restarted["ok"], true, "{restarted}");
    let new_term_id = restarted["value"]["terminal"]["terminalId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(
        new_term_id, term_id,
        "restart should allocate a fresh terminal on Host B"
    );
    assert!(mesh.a.core.as_ref().unwrap().run_envs().is_empty());
    assert_eq!(mesh.b.core.as_ref().unwrap().run_envs().len(), 2);

    send_json(
        &mut ws,
        json!({
            "type": "terminal_close",
            "reqId": "t-close",
            "clientRequestId": "tc-close",
            "terminalId": new_term_id,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let closed = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "t-close"
    })
    .await;
    assert_eq!(closed["ok"], true, "{closed}");

    // A close of the terminal that is already gone (a resend, or another view closed it first) succeeds, as it does
    // on this machine's own terminals, and it asks Host B's core to end nothing.
    let ends = |mesh: &Mesh| {
        let log = mesh.b.core.as_ref().unwrap().log();
        log.iter()
            .filter(|entry| entry.starts_with("kill ") || entry.starts_with("rm "))
            .count()
    };
    let ended = ends(&mesh);
    for (req, id) in [
        ("t-close-again", new_term_id.as_str()),
        ("t-close-never", "t9999"),
    ] {
        send_json(
            &mut ws,
            json!({
                "type": "terminal_close",
                "reqId": req,
                "clientRequestId": format!("c-{req}"),
                "terminalId": id,
                "threadId": remote_tid.as_str(),
                "machine": remote_machine()
            }),
        )
        .await;
        let again = read_until(&mut ws, |v| {
            v["type"] == "command_result" && v["reqId"] == req
        })
        .await;
        assert_eq!(again["ok"], true, "{again}");
        assert_eq!(again["value"]["accepted"], true, "{again}");
    }
    assert_eq!(ends(&mesh), ended, "nothing was left to end");
    // Only the close treats a missing terminal as done. Every other use of one is still refused, so a peer cannot get
    // hold of an id a later terminal of another thread will have.
    for (req, kind) in [
        ("t-clear-gone", "terminal_clear"),
        ("t-restart-gone", "terminal_restart"),
    ] {
        let mut frame = json!({
            "type": kind,
            "reqId": req,
            "clientRequestId": format!("c-{req}"),
            "terminalId": "t9999",
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        });
        if kind == "terminal_restart" {
            frame["cols"] = json!(80);
            frame["rows"] = json!(24);
        }
        send_json(&mut ws, frame).await;
        let refused = read_until(&mut ws, |v| {
            v["type"] == "command_result" && v["reqId"] == req
        })
        .await;
        assert_eq!(refused["ok"], false, "{refused}");
    }
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_terminal",
            "subId": "sub-term-gone",
            "terminalId": "t9999",
            "cols": 80,
            "rows": 24,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    read_until(&mut ws, |v| {
        v["type"] == "error" && v["subId"] == "sub-term-gone"
    })
    .await;

    send_json(&mut ws, json!({"type": "unsubscribe", "subId": "sub-term"})).await;

    // 7. Offline subscribe_terminal & subscribe_workspace fail closed with remote_unreachable naming Mac B
    mesh.dialer
        .online
        .store(false, std::sync::atomic::Ordering::SeqCst);
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_terminal",
            "subId": "sub-term-offline",
            "terminalId": new_term_id,
            "cols": 80,
            "rows": 24,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let term_err = read_until(&mut ws, |v| {
        v["type"] == "error" && v["subId"] == "sub-term-offline"
    })
    .await;
    assert_eq!(term_err["code"], "remote_unreachable", "{term_err}");
    assert!(
        term_err["message"].as_str().unwrap().contains("Mac B"),
        "{term_err}"
    );

    send_json(
        &mut ws,
        json!({
            "type": "subscribe_workspace",
            "subId": "sub-ws-offline",
            "cwd": remote_cwd,
            "directories": [""],
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let ws_err = read_until(&mut ws, |v| {
        v["type"] == "error" && v["subId"] == "sub-ws-offline"
    })
    .await;
    assert_eq!(ws_err["code"], "remote_unreachable", "{ws_err}");
    assert!(
        ws_err["message"].as_str().unwrap().contains("Mac B"),
        "{ws_err}"
    );

    mesh.close().await;
}

#[tokio::test]
async fn remote_workspace_rebind_cannot_escape_thread_workspace() {
    let mesh = Mesh::new(false).await;
    let repo = tempfile::tempdir().unwrap();
    let sibling_parent = tempfile::tempdir().unwrap();
    let sibling = sibling_parent.path().join("checkout");
    git(repo.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(repo.path().join("README"), "base\n").unwrap();
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-q", "-m", "initial"]);
    let restricted = repo.path().join("restricted");
    std::fs::create_dir(&restricted).unwrap();
    git(
        repo.path(),
        &[
            "worktree",
            "add",
            "-b",
            "feature",
            sibling.to_str().unwrap(),
        ],
    );
    let tid = start_thread_in(&mesh.b.host, &restricted).await;
    let _known_sibling = start_thread_in(&mesh.b.host, &sibling).await;
    let before = mesh.b.host.store().card(&tid).unwrap();
    let mut ws = mesh.connect().await;
    send_json(&mut ws, json!({"type":"change_thread_workspace", "reqId":"remote-move", "clientRequestId":"remote-move", "threadId":tid.as_str(), "machine":remote_machine(), "workspaceStrategy":{"type":"existing_worktree", "worktreePath":sibling, "branch":"feature"}})).await;
    let reply = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "remote-move"
    })
    .await;
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["error"]["code"], "permission_denied", "{reply}");
    assert_eq!(reply["error"]["reason"], "not_allowed", "{reply}");
    send_json(&mut ws, json!({"type":"change_thread_workspace", "reqId":"remote-move-retry", "clientRequestId":"remote-move", "threadId":tid.as_str(), "machine":remote_machine(), "workspaceStrategy":{"type":"existing_worktree", "worktreePath":sibling, "branch":"feature"}})).await;
    let retry = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "remote-move-retry"
    })
    .await;
    assert_eq!(retry["ok"], false, "{retry}");
    assert_eq!(retry["error"]["reason"], "not_allowed", "{retry}");
    let after = mesh.b.host.store().card(&tid).unwrap();
    assert_eq!(after.workspace, before.workspace);
    assert_eq!(after.resolved_cwd(), before.resolved_cwd());
    send_json(&mut ws, json!({"type":"handoff_worktree", "reqId":"remote-handoff", "clientRequestId":"remote-handoff", "threadId":tid.as_str(), "machine":remote_machine(), "branch":"restricted-handoff", "baseRef":"main", "startFromOrigin":false})).await;
    let handoff = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "remote-handoff"
    })
    .await;
    assert_eq!(handoff["ok"], false, "{handoff}");
    assert_eq!(handoff["error"]["reason"], "not_allowed", "{handoff}");
    let after_handoff = mesh.b.host.store().card(&tid).unwrap();
    assert_eq!(after_handoff.workspace, before.workspace);
    assert_eq!(after_handoff.resolved_cwd(), before.resolved_cwd());
    // A missing managed worktree still uses the recorded project root for restore. A subdirectory
    // root must not authorize Git operations on its parent repository.
    let restore_root = restricted.join("restore-source");
    std::fs::create_dir(&restore_root).unwrap();
    let restore_tid = start_thread_in(&mesh.b.host, &restore_root).await;
    let missing = mesh.b._dir.path().join("worktrees").join("missing-scoped");
    let workspace: ThreadWorkspace = serde_json::from_value(json!({
        "mode":"worktree", "root":restore_root, "worktreePath":missing,
        "branch":"feature", "baseRef":"main", "managed":true, "preparation":"ready"
    }))
    .unwrap();
    mesh.b
        .host
        .append(
            &restore_tid,
            vec![goat2_host::worktree::wiring::workspace_changed(
                workspace.clone(),
            )],
        )
        .unwrap();
    for mode in ["restore", "fresh"] {
        send_json(&mut ws, json!({"type":"restore_thread_workspace", "reqId":mode, "clientRequestId":mode, "threadId":restore_tid.as_str(), "machine":remote_machine(), "mode":mode})).await;
        let refusal = read_until(&mut ws, |v| {
            v["type"] == "command_result" && v["reqId"] == mode
        })
        .await;
        assert_eq!(refusal["error"]["reason"], "not_allowed", "{refusal}");
        assert!(!missing.exists());
        assert_eq!(
            mesh.b.host.store().card(&restore_tid).unwrap().workspace,
            Some(workspace.clone())
        );
    }
    // A previously successful receipt cannot bypass a later, narrower workspace boundary.
    let cached_tid = start_thread_in(&mesh.b.host, repo.path()).await;
    let change = json!({"type":"change_thread_workspace", "reqId":"cache-first", "clientRequestId":"cache-key", "threadId":cached_tid.as_str(), "machine":remote_machine(), "workspaceStrategy":{"type":"root"}});
    send_json(&mut ws, change.clone()).await;
    let first = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "cache-first"
    })
    .await;
    assert_eq!(first["ok"], true, "{first}");
    let scoped: ThreadWorkspace = serde_json::from_value(json!({"mode":"local", "root":restricted, "worktreePath":null, "branch":null, "baseRef":null, "managed":false, "preparation":null})).unwrap();
    mesh.b
        .host
        .append(
            &cached_tid,
            vec![goat2_host::worktree::wiring::workspace_changed(
                scoped.clone(),
            )],
        )
        .unwrap();
    let mut retry = change;
    retry["reqId"] = json!("cache-retry");
    send_json(&mut ws, retry).await;
    let cached = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "cache-retry"
    })
    .await;
    assert_eq!(cached["ok"], false, "{cached}");
    assert_eq!(cached["error"]["reason"], "not_allowed", "{cached}");
    assert_eq!(
        mesh.b.host.store().card(&cached_tid).unwrap().workspace,
        Some(scoped)
    );
    send_json(&mut ws, json!({"type":"workspace_read_file", "reqId":"escape-after", "clientRequestId":"escape-after", "threadId":tid.as_str(), "machine":remote_machine(), "cwd":sibling, "relativePath":"README"})).await;
    let escaped = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "escape-after"
    })
    .await;
    assert_eq!(escaped["ok"], false, "{escaped}");
    assert_eq!(escaped["error"]["reason"], "not_allowed", "{escaped}");
    mesh.close().await;
}

#[tokio::test]
async fn remote_git_status_actions_branches_refs_diff_and_role_authorization() {
    let mesh = Mesh::new(false).await;
    let remote_repo = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
        .join(".cache/goat2/scratch/pr_host_methods/review_remote_panel");
    if remote_repo.exists() {
        std::fs::remove_dir_all(&remote_repo).unwrap();
    }
    std::fs::create_dir_all(&remote_repo).unwrap();
    git(remote_repo.as_path(), &["init", "-q", "-b", "main"]);
    // Host B's `git_run_action` commits inside this fixture without the test helper's `GIT_*` env
    // vars, so set repo-local identity for CI runners that have no global gitconfig or GECOS name.
    git(remote_repo.as_path(), &["config", "user.name", "Test User"]);
    git(
        remote_repo.as_path(),
        &["config", "user.email", "test@example.com"],
    );
    std::fs::write(remote_repo.as_path().join("README.md"), "base\n").unwrap();
    git(remote_repo.as_path(), &["add", "."]);
    git(remote_repo.as_path(), &["commit", "-q", "-m", "initial"]);
    let base_head = git(remote_repo.as_path(), &["rev-parse", "HEAD"]);
    std::fs::write(remote_repo.as_path().join("README.md"), "modified-on-b\n").unwrap();

    let remote_tid = start_thread_in(&mesh.b.host, remote_repo.as_path()).await;
    let remote_cwd = remote_repo.as_path().to_str().unwrap();

    let mut ws = mesh.connect().await;

    // 1. git_status on Host B
    send_json(
        &mut ws,
        json!({
            "type": "git_status",
            "reqId": "g-status",
            "clientRequestId": "gc-status",
            "cwd": remote_cwd,
            "threadId": remote_tid.as_str(),
            "includePr": false,
            "machine": remote_machine()
        }),
    )
    .await;
    let status = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "g-status"
    })
    .await;
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(status["value"]["gitStatus"]["isRepo"], true);
    assert_eq!(status["value"]["gitStatus"]["refName"], "main");
    assert_eq!(status["value"]["gitStatus"]["hasWorkingTreeChanges"], true);

    send_json(&mut ws, json!({"type":"git_prepare_pull_request_thread", "reqId":"remote-pr-worktree", "clientRequestId":"remote-pr-worktree", "cwd":remote_cwd, "threadId":remote_tid.as_str(), "reference":{"host":"github.com","repository":"owner/repo","number":7}, "mode":"worktree", "machine":remote_machine()})).await;
    let denied = read_until(&mut ws, |v| v["reqId"] == "remote-pr-worktree").await;
    // B serves the native forge by default (Forge Track B Step 6A): the owner accepts worktree mode (L6) and
    // refuses because B's repository has no remote to check the pull request out from, before any checkout.
    assert_eq!(denied["ok"], false, "{denied}");
    assert_eq!(denied["error"]["reason"], "failed_precondition", "{denied}");
    assert_eq!(
        denied["error"]["message"], "No git remote is configured for this repository.",
        "{denied}"
    );
    assert_eq!(
        git(remote_repo.as_path(), &["rev-parse", "HEAD"]),
        base_head
    );

    // 2. list_refs on Host B
    send_json(
        &mut ws,
        json!({
            "type": "list_refs",
            "reqId": "g-refs",
            "clientRequestId": "gc-refs",
            "cwd": remote_cwd,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let refs = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "g-refs"
    })
    .await;
    assert_eq!(refs["ok"], true, "{refs}");
    assert_eq!(refs["value"]["listRefs"]["isRepo"], true);
    assert!(
        refs["value"]["listRefs"]["refs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "main")
    );

    // 3. git_create_branch + git_run_action (commit) on Host B
    send_json(
        &mut ws,
        json!({
            "type": "git_create_branch",
            "reqId": "g-br",
            "clientRequestId": "gc-br",
            "cwd": remote_cwd,
            "branch": "feature/remote-test",
            "checkout": true,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let br = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "g-br"
    })
    .await;
    assert_eq!(br["ok"], true, "{br}");
    assert_eq!(
        git(remote_repo.as_path(), &["branch", "--show-current"]),
        "feature/remote-test"
    );

    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "reqId": "g-commit",
            "clientRequestId": "gc-commit",
            "cwd": remote_cwd,
            "action": "commit",
            "commitMessage": "Remote commit from Mac A",
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let committed = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "g-commit"
    })
    .await;
    assert_eq!(committed["ok"], true, "{committed}");
    assert_ne!(
        git(remote_repo.as_path(), &["rev-parse", "HEAD"]),
        base_head
    );

    // Checkout also reaches the owner and changes its real checkout.
    for (req, branch) in [
        ("g-switch-main", "main"),
        ("g-switch-feature", "feature/remote-test"),
    ] {
        send_json(&mut ws, json!({"type":"git_checkout_branch", "reqId":req, "clientRequestId":req, "cwd":remote_cwd, "branch":branch, "threadId":remote_tid.as_str(), "machine":remote_machine()})).await;
        let reply = read_until(&mut ws, |v| {
            v["type"] == "command_result" && v["reqId"] == req
        })
        .await;
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(
            git(remote_repo.as_path(), &["branch", "--show-current"]),
            branch
        );
    }

    // 4. vcs_diff on Host B (branch vs main)
    send_json(
        &mut ws,
        json!({
            "type": "vcs_diff",
            "reqId": "g-diff",
            "threadId": remote_tid.as_str(),
            "scope": "branch",
            "baseRef": "main",
            "machine": remote_machine()
        }),
    )
    .await;
    let diff = read_until(&mut ws, |v| {
        v["type"] == "vcs_diff" && v["reqId"] == "g-diff"
    })
    .await;
    assert_eq!(diff["machine"]["nodeId"], "device-b", "{diff}");
    assert_eq!(diff["diff"]["state"], "ready", "{diff}");
    assert!(
        diff["diff"]["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["path"] == "README.md"),
        "{diff}"
    );

    // 4b. vcs_diff_file_contents on Host B returns full old/new blobs for README.md
    send_json(
        &mut ws,
        json!({
            "type": "vcs_diff_file_contents",
            "reqId": "g-fc",
            "threadId": remote_tid.as_str(),
            "from": diff["diff"]["from"],
            "to": diff["diff"]["to"],
            "oldPath": "README.md",
            "newPath": "README.md",
            "changeType": "change",
            "machine": remote_machine()
        }),
    )
    .await;
    let fc = read_until(&mut ws, |v| {
        v["type"] == "vcs_diff_file_contents" && v["reqId"] == "g-fc"
    })
    .await;
    assert_eq!(fc["machine"]["nodeId"], "device-b", "{fc}");
    assert_eq!(fc["contents"]["oldContents"], "base\n", "{fc}");
    assert_eq!(fc["contents"]["newContents"], "modified-on-b\n", "{fc}");

    // 5. Authorization fail-closed: demote node-a to Worker -> ControlThreads denied!
    mesh.access.set_member_role("node-a", PeerRole::Worker);
    send_json(
        &mut ws,
        json!({
            "type": "git_status",
            "reqId": "g-worker-denied",
            "clientRequestId": "gc-worker-denied",
            "cwd": remote_cwd,
            "threadId": remote_tid.as_str(),
            "includePr": false,
            "machine": remote_machine()
        }),
    )
    .await;
    let denied = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "g-worker-denied"
    })
    .await;
    assert_eq!(denied["ok"], false, "{denied}");

    mesh.close().await;
}

/// Dialer serving a minimal peer speaking `MeshHello` WITHOUT `ui_remote_panels/1`.
struct OutdatedPeerDialer;

#[async_trait]
impl PeerDialer for OutdatedPeerDialer {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        if host != "device-b" {
            return Err(RemoteDialError::UnknownPeer(host.to_owned()));
        }
        let (client, server) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let Ok(mut ws) = tokio_tungstenite::accept_async(server).await else {
                return;
            };
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: vec!["cards".into(), "remote_dispatch/1".into()],
                    host_version: "0.1.0-old".into(),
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

#[tokio::test]
async fn outdated_peer_without_ui_remote_panels_returns_remote_outdated() {
    let a = open_test_host("device-a", "Mac A", false).await;
    a.host.set_peer_dialer(Arc::new(OutdatedPeerDialer));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let app = router(Arc::new(a.host.clone()));
    let ui_server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(format!("{url}?token=ui-token"))
        .await
        .unwrap()
        .0;

    // 1. Unary panel RPC (workspace_read_file) -> remote_outdated with plain message
    send_json(
        &mut ws,
        json!({
            "type": "workspace_read_file",
            "reqId": "old-read",
            "clientRequestId": "c-old-read",
            "cwd": "/repo",
            "relativePath": "README.md",
            "threadId": "thr-old",
            "machine": remote_machine()
        }),
    )
    .await;
    let read_res = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "old-read"
    })
    .await;
    assert_eq!(read_res["ok"], false, "{read_res}");
    assert_eq!(read_res["error"]["reason"], "remote_outdated", "{read_res}");
    let read_msg = read_res["error"]["message"].as_str().unwrap();
    assert!(read_msg.contains("Mac B"), "{read_res}");
    assert!(read_msg.contains("older GOAT 2"), "{read_res}");

    // 2. Unary vcs_diff -> error frame with remote_outdated
    send_json(
        &mut ws,
        json!({
            "type": "vcs_diff",
            "reqId": "old-diff",
            "threadId": "thr-old",
            "scope": "working",
            "machine": remote_machine()
        }),
    )
    .await;
    let diff_err = read_until(&mut ws, |v| {
        v["type"] == "error" && v["reqId"] == "old-diff"
    })
    .await;
    assert_eq!(diff_err["code"], "remote_outdated", "{diff_err}");
    assert!(
        diff_err["message"]
            .as_str()
            .unwrap()
            .contains("older GOAT 2"),
        "{diff_err}"
    );

    // 3. Streaming subscribe_terminal and subscribe_workspace -> remote_outdated
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_terminal",
            "subId": "old-sub-term",
            "terminalId": "t1",
            "cols": 80,
            "rows": 24,
            "threadId": "thr-old",
            "machine": remote_machine()
        }),
    )
    .await;
    let sub_term_err = read_until(&mut ws, |v| {
        v["type"] == "error" && v["subId"] == "old-sub-term"
    })
    .await;
    assert_eq!(sub_term_err["code"], "remote_outdated", "{sub_term_err}");
    assert!(
        sub_term_err["message"].as_str().unwrap().contains("Mac B"),
        "{sub_term_err}"
    );

    send_json(
        &mut ws,
        json!({
            "type": "subscribe_workspace",
            "subId": "old-sub-ws",
            "cwd": "/repo",
            "directories": [""],
            "threadId": "thr-old",
            "machine": remote_machine()
        }),
    )
    .await;
    let sub_ws_err = read_until(&mut ws, |v| {
        v["type"] == "error" && v["subId"] == "old-sub-ws"
    })
    .await;
    assert_eq!(sub_ws_err["code"], "remote_outdated", "{sub_ws_err}");
    assert!(
        sub_ws_err["message"]
            .as_str()
            .unwrap()
            .contains("older GOAT 2"),
        "{sub_ws_err}"
    );

    a.host.shutdown().await;
    ui_server.abort();
}

/// Lane goat2_git_sync wiring: Git Pull on a thread that lives on another machine is forwarded to
/// the owner, fast-forwards the owner's checkout and keeps the same peer role gate as the other
/// git panel writes (GOAT 1 vcs.pull, packages/contracts/src/git.ts:129-132 @ 064e2b2814d).
#[tokio::test]
async fn remote_git_pull_fast_forwards_the_owner_checkout() {
    let mesh = Mesh::new(false).await;
    let root = tempfile::tempdir().unwrap();
    let bare = root.path().join("origin.git");
    let work = root.path().join("work");
    let other = root.path().join("other");
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "-q", "--bare", "-b", "main"]);
    git(
        root.path(),
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            work.to_str().unwrap(),
        ],
    );
    git(&work, &["config", "user.name", "Test User"]);
    git(&work, &["config", "user.email", "test@example.com"]);
    std::fs::write(work.join("README.md"), "base\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "initial"]);
    git(&work, &["push", "-q", "-u", "origin", "main"]);
    git(
        root.path(),
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    git(&other, &["config", "user.name", "Test User"]);
    git(&other, &["config", "user.email", "test@example.com"]);
    std::fs::write(other.join("README.md"), "upstream change\n").unwrap();
    git(&other, &["commit", "-q", "-am", "upstream"]);
    git(&other, &["push", "-q"]);
    let upstream_head = git(&other, &["rev-parse", "HEAD"]);
    let before = git(&work, &["rev-parse", "HEAD"]);
    assert_ne!(before, upstream_head);

    let remote_tid = start_thread_in(&mesh.b.host, &work).await;
    let remote_cwd = work.to_str().unwrap();
    let mut ws = mesh.connect().await;

    send_json(
        &mut ws,
        json!({
            "type": "git_pull",
            "reqId": "g-pull",
            "clientRequestId": "gc-pull",
            "cwd": remote_cwd,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let pulled = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "g-pull"
    })
    .await;
    assert_eq!(pulled["ok"], true, "{pulled}");
    assert_eq!(pulled["value"]["gitPull"]["status"], "pulled", "{pulled}");
    assert_eq!(pulled["value"]["gitPull"]["refName"], "main", "{pulled}");
    assert_eq!(git(&work, &["rev-parse", "HEAD"]), upstream_head);

    // Same fail-closed role gate as git_run_action: a Worker peer may not pull on host B.
    mesh.access.set_member_role("node-a", PeerRole::Worker);
    send_json(
        &mut ws,
        json!({
            "type": "git_pull",
            "reqId": "g-pull-denied",
            "clientRequestId": "gc-pull-denied",
            "cwd": remote_cwd,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let denied = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "g-pull-denied"
    })
    .await;
    assert_eq!(denied["ok"], false, "{denied}");
    mesh.close().await;
}

#[tokio::test]
async fn remote_preparing_worktree_refuses_writes_git_and_terminal() {
    let mesh = Mesh::new(cfg!(unix)).await;
    let project_root = tempfile::tempdir().unwrap();
    git(project_root.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(project_root.path().join("README.md"), "main-root\n").unwrap();
    git(project_root.path(), &["add", "."]);
    git(project_root.path(), &["commit", "-q", "-m", "initial"]);
    let head_before = git(project_root.path(), &["rev-parse", "HEAD"]);
    let root_str = project_root.path().to_str().unwrap();

    // Seed a worktree thread on Host B whose worktree is still Preparing (never Ready).
    let preparing_tid = ThreadId::new("thr-preparing-wt");
    mesh.b
        .host
        .store()
        .create(
            &preparing_tid,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "Preparing worktree".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: Some(ThreadWorkspace {
                    mode: ThreadEnvMode::Worktree,
                    root: root_str.to_owned(),
                    worktree_path: None,
                    branch: Some("goat/preparing".into()),
                    base_ref: Some("main".into()),
                    managed: true,
                    preparation: Some(WorktreePreparation::Preparing),
                    note: None,
                    repository: None,
                    same_repository: None,
                }),
                client_request_id: None,
                request_hash: None,
                engine: EngineConfig {
                    additional_workspace_roots: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "m".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::ApprovalRequired,
                    cwd: root_str.to_owned(),
                    interaction_mode: None,
                },
                follow_up_mode: FollowUpMode::Followup,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();

    let mut ws = mesh.connect().await;

    // 1. workspace_write_file refused, main checkout untouched
    send_json(
        &mut ws,
        json!({
            "type": "workspace_write_file",
            "reqId": "p-write",
            "clientRequestId": "pc-write",
            "cwd": root_str,
            "relativePath": "README.md",
            "contents": "corrupted-main\n",
            "threadId": preparing_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let write_res = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "p-write"
    })
    .await;
    assert_eq!(write_res["ok"], false, "{write_res}");
    assert_eq!(write_res["error"]["reason"], "not_available", "{write_res}");
    assert_eq!(
        std::fs::read_to_string(project_root.path().join("README.md")).unwrap(),
        "main-root\n"
    );

    // 2. workspace_read_file & git_status refused
    send_json(
        &mut ws,
        json!({
            "type": "workspace_read_file",
            "reqId": "p-read",
            "clientRequestId": "pc-read",
            "cwd": root_str,
            "relativePath": "README.md",
            "threadId": preparing_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let read_res = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "p-read"
    })
    .await;
    assert_eq!(read_res["ok"], false, "{read_res}");
    assert_eq!(read_res["error"]["reason"], "not_available", "{read_res}");

    send_json(
        &mut ws,
        json!({
            "type": "git_status",
            "reqId": "p-gstatus",
            "clientRequestId": "pc-gstatus",
            "cwd": root_str,
            "threadId": preparing_tid.as_str(),
            "includePr": false,
            "machine": remote_machine()
        }),
    )
    .await;
    let gstatus = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "p-gstatus"
    })
    .await;
    assert_eq!(gstatus["ok"], false, "{gstatus}");
    assert_eq!(gstatus["error"]["reason"], "not_available", "{gstatus}");

    // 3. git_create_branch & git_run_action refused, main repo HEAD & branch untouched
    send_json(
        &mut ws,
        json!({
            "type": "git_create_branch",
            "reqId": "p-gbr",
            "clientRequestId": "pc-gbr",
            "cwd": root_str,
            "branch": "should-not-exist",
            "checkout": true,
            "threadId": preparing_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let gbr = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "p-gbr"
    })
    .await;
    assert_eq!(gbr["ok"], false, "{gbr}");
    assert_eq!(gbr["error"]["reason"], "not_available", "{gbr}");
    assert_eq!(
        git(project_root.path(), &["branch", "--show-current"]),
        "main"
    );
    assert_eq!(
        git(project_root.path(), &["rev-parse", "HEAD"]),
        head_before
    );

    // 4. terminal_open (both with explicit cwd and without cwd) and terminal_open_tui refused
    for (req_id, cwd_field) in [("p-term-cwd", Some(root_str)), ("p-term-nocwd", None)] {
        let mut frame = json!({
            "type": "terminal_open",
            "reqId": req_id,
            "clientRequestId": format!("c-{req_id}"),
            "threadId": preparing_tid.as_str(),
            "cols": 80,
            "rows": 24,
            "machine": remote_machine()
        });
        if let Some(c) = cwd_field {
            frame["cwd"] = json!(c);
        }
        send_json(&mut ws, frame).await;
        let term_res = read_until(&mut ws, |v| {
            v["type"] == "command_result" && v["reqId"] == req_id
        })
        .await;
        assert_eq!(term_res["ok"], false, "{term_res}");
        assert_eq!(term_res["error"]["reason"], "not_available", "{term_res}");
    }
    #[cfg(unix)]
    assert!(mesh.b.core.as_ref().unwrap().run_envs().is_empty());

    send_json(
        &mut ws,
        json!({
            "type": "terminal_open_tui",
            "reqId": "p-tui",
            "clientRequestId": "pc-tui",
            "threadId": preparing_tid.as_str(),
            "cols": 80,
            "rows": 24,
            "machine": remote_machine()
        }),
    )
    .await;
    let tui_res = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "p-tui"
    })
    .await;
    assert_eq!(tui_res["ok"], false, "{tui_res}");
    assert_eq!(tui_res["error"]["reason"], "not_available", "{tui_res}");

    // 5. subscribe_workspace refused on /mesh/panel_stream
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_workspace",
            "subId": "p-sub-ws",
            "cwd": root_str,
            "directories": [""],
            "threadId": preparing_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let sub_ws_err = read_until(&mut ws, |v| {
        v["type"] == "error" && v["subId"] == "p-sub-ws"
    })
    .await;
    assert_eq!(sub_ws_err["code"], "not_available", "{sub_ws_err}");

    // 6. vcs_diff is refused with not_available (never falls back to main checkout)
    send_json(
        &mut ws,
        json!({
            "type": "vcs_diff",
            "reqId": "p-diff",
            "threadId": preparing_tid.as_str(),
            "scope": "working",
            "machine": remote_machine()
        }),
    )
    .await;
    let diff = read_until(&mut ws, |v| v["type"] == "error" && v["reqId"] == "p-diff").await;
    assert_eq!(diff["code"], "not_available", "{diff}");

    mesh.close().await;
}

#[tokio::test]
async fn missing_thread_id_and_revoked_peer_fail_closed() {
    let mesh = Mesh::new(false).await;
    let remote_ws = tempfile::tempdir().unwrap();
    std::fs::write(remote_ws.path().join("note.txt"), "keep\n").unwrap();
    let remote_tid = start_thread_in(&mesh.b.host, remote_ws.path()).await;
    let remote_cwd = remote_ws.path().to_str().unwrap();

    let mut ws = mesh.connect().await;

    // 1. Remote workspace_write_file without threadId is refused at frame deserialization (DF3 required threadId)
    send_json(
        &mut ws,
        json!({
            "type": "workspace_write_file",
            "reqId": "no-tid-write",
            "clientRequestId": "c-no-tid-write",
            "cwd": remote_cwd,
            "relativePath": "note.txt",
            "contents": "overwrite\n",
            "machine": remote_machine()
        }),
    )
    .await;
    let no_tid_write = read_until(&mut ws, |v| {
        v["type"] == "error" && v["code"] == "bad_frame"
    })
    .await;
    assert_eq!(no_tid_write["code"], "bad_frame", "{no_tid_write}");
    assert_eq!(
        std::fs::read_to_string(remote_ws.path().join("note.txt")).unwrap(),
        "keep\n"
    );

    // 1b. Remote workspace_read_file without threadId is refused before dialing peer
    send_json(
        &mut ws,
        json!({
            "type": "workspace_read_file",
            "reqId": "no-tid-read",
            "clientRequestId": "c-no-tid-read",
            "cwd": remote_cwd,
            "relativePath": "note.txt",
            "machine": remote_machine()
        }),
    )
    .await;
    let no_tid = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "no-tid-read"
    })
    .await;
    assert_eq!(no_tid["ok"], false, "{no_tid}");
    assert_eq!(no_tid["error"]["reason"], "invalid_request", "{no_tid}");

    // 2. Remote subscribe_workspace & subscribe_terminal without threadId fail closed
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_workspace",
            "subId": "no-tid-ws",
            "cwd": remote_cwd,
            "directories": [""],
            "machine": remote_machine()
        }),
    )
    .await;
    let ws_err = read_until(&mut ws, |v| {
        v["type"] == "error" && v["subId"] == "no-tid-ws"
    })
    .await;
    assert_eq!(ws_err["code"], "bad_frame", "{ws_err}");

    send_json(
        &mut ws,
        json!({
            "type": "subscribe_terminal",
            "subId": "no-tid-term",
            "terminalId": "t1",
            "cols": 80,
            "rows": 24,
            "machine": remote_machine()
        }),
    )
    .await;
    let term_err = read_until(&mut ws, |v| {
        v["type"] == "error" && v["subId"] == "no-tid-term"
    })
    .await;
    assert_eq!(term_err["code"], "bad_frame", "{term_err}");

    // 3. Explicit revocation of node-a fails closed for both RPC and panel_stream
    mesh.access.revoke_member("node-a");
    send_json(
        &mut ws,
        json!({
            "type": "workspace_read_file",
            "reqId": "revoked-read",
            "clientRequestId": "c-revoked-read",
            "cwd": remote_cwd,
            "relativePath": "note.txt",
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let revoked = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "revoked-read"
    })
    .await;
    assert_eq!(revoked["ok"], false, "{revoked}");

    send_json(
        &mut ws,
        json!({
            "type": "subscribe_workspace",
            "subId": "revoked-ws",
            "cwd": remote_cwd,
            "directories": [""],
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let revoked_ws = read_until(&mut ws, |v| {
        v["type"] == "error" && v["subId"] == "revoked-ws"
    })
    .await;
    assert_eq!(revoked_ws["code"], "remote_unreachable", "{revoked_ws}");

    mesh.close().await;
}

#[tokio::test]
async fn workspaceless_bot_thread_refuses_remote_read_terminal_and_git() {
    let mesh = Mesh::new(true).await;
    let bot_tid = ThreadId::new("bot-no-ws");
    mesh.b
        .host
        .store()
        .create(
            &bot_tid,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::Bot,
                title: "bot without workspace".into(),
                project_id: None,
                bot_id: Some("bot-1".into()),
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: EngineConfig {
                    additional_workspace_roots: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "m".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::ApprovalRequired,
                    cwd: String::new(),
                    interaction_mode: None,
                },
                follow_up_mode: FollowUpMode::Followup,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();

    let probe_dir = tempfile::tempdir().unwrap();
    let probe_cwd = probe_dir.path().to_str().unwrap();
    let mut ws = mesh.connect().await;

    for (req_id, frame) in [
        (
            "bot-read",
            json!({
                "type": "workspace_read_file",
                "reqId": "bot-read",
                "clientRequestId": "c-bot-read",
                "cwd": probe_cwd,
                "relativePath": "a.txt",
                "threadId": bot_tid.as_str(),
                "machine": remote_machine()
            }),
        ),
        (
            "bot-list",
            json!({
                "type": "workspace_list_entries",
                "reqId": "bot-list",
                "clientRequestId": "c-bot-list",
                "cwd": probe_cwd,
                "directoryPath": "",
                "threadId": bot_tid.as_str(),
                "machine": remote_machine()
            }),
        ),
        (
            "bot-term",
            json!({
                "type": "terminal_open",
                "reqId": "bot-term",
                "clientRequestId": "c-bot-term",
                "threadId": bot_tid.as_str(),
                "cols": 80,
                "rows": 24,
                "machine": remote_machine()
            }),
        ),
        (
            "bot-git",
            json!({
                "type": "git_status",
                "reqId": "bot-git",
                "clientRequestId": "c-bot-git",
                "cwd": probe_cwd,
                "threadId": bot_tid.as_str(),
                "machine": remote_machine()
            }),
        ),
    ] {
        send_json(&mut ws, frame).await;
        let reply = read_until(&mut ws, |v| {
            v["type"] == "command_result" && v["reqId"] == req_id
        })
        .await;
        assert_eq!(
            reply["ok"], false,
            "bot thread must refuse {req_id}: {reply}"
        );
        assert_eq!(
            reply["error"]["reason"], "workspace_path_outside_root",
            "expected workspace_path_outside_root for {req_id}: {reply}"
        );
    }

    mesh.close().await;
}

/// Regression for #6968: a workspaceless Bot thread on Machine B keeps refusing remote file reads,
/// terminals, and Git, while allowing `workspace_asset_url` (`ui_asset_open`) ONLY for valid media
/// explicitly named in that thread's own assistant or tool output — strictly refusing unreferenced
/// images, user-message-only paths, secret paths, non-media files, relative paths without a matching
/// thread cwd / reference, path traversal, and symlink escapes.
#[cfg(unix)]
#[tokio::test]
async fn workspaceless_bot_thread_allows_only_referenced_media_assets_over_peer_rpc() {
    use goat2_contracts::{
        Actor, AssistantMessagePhase, CreationSource, ItemCompleted, ItemId, LogEvent, MessageId,
        RunId, TurnItemBody, TurnItemStatus, UserMessageInputIntent,
    };

    const VALID_PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89";

    let mesh = Mesh::new(true).await;

    let base_dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(base_dir.path()).unwrap();
    let fake_home = base.join("home-me");
    let media_dir = fake_home.join("some-folder");
    let ref_folder = fake_home.join("ref-folder");
    let other_dir = base.join("other");
    let ssh_dir = fake_home.join(".ssh");
    for d in [&media_dir, &ref_folder, &other_dir, &ssh_dir] {
        std::fs::create_dir_all(d).unwrap();
    }

    let assistant_png = media_dir.join("shot.png");
    let tool_png = other_dir.join("tool-shot.png");
    let folder_png = ref_folder.join("in-folder.png");
    let unreferenced_png = media_dir.join("unreferenced.png");
    let user_only_png = other_dir.join("user-only.png");
    let relative_only_png = fake_home.join("rel-only.png");
    let outside_private_png = other_dir.join("private.png");
    let escaped_symlink_png = ref_folder.join("escape.png");
    let secret_ssh_key = ssh_dir.join("id_rsa");
    let secret_ssh_png = ssh_dir.join("id_ed25519.png");
    let secret_env = media_dir.join(".env");
    let non_media_txt = media_dir.join("notes.txt");
    let non_media_hwp = media_dir.join("doc.hwp");
    let fake_png = media_dir.join("fake.png");

    std::fs::write(&assistant_png, VALID_PNG).unwrap();
    std::fs::write(&tool_png, VALID_PNG).unwrap();
    std::fs::write(&folder_png, VALID_PNG).unwrap();
    std::fs::write(&unreferenced_png, VALID_PNG).unwrap();
    std::fs::write(&user_only_png, VALID_PNG).unwrap();
    std::fs::write(&relative_only_png, VALID_PNG).unwrap();
    std::fs::write(&outside_private_png, VALID_PNG).unwrap();
    std::os::unix::fs::symlink(&outside_private_png, &escaped_symlink_png).unwrap();
    std::fs::write(&secret_ssh_key, b"PRIVATE KEY").unwrap();
    std::fs::write(&secret_ssh_png, VALID_PNG).unwrap();
    std::fs::write(&secret_env, b"SECRET=1").unwrap();
    std::fs::write(&non_media_txt, b"plain text").unwrap();
    std::fs::write(&non_media_hwp, b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1hwp").unwrap();
    std::fs::write(&fake_png, b"<html><script>alert(1)</script></html>").unwrap();

    let bot_home_tid = ThreadId::new("bot-no-ws-home");
    let bot_empty_tid = ThreadId::new("bot-no-ws-empty");
    let make_bot_created = |cwd: String| ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::Bot,
        title: "bot without workspace".into(),
        project_id: None,
        bot_id: Some("bot-1".into()),
        parent: None,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: EngineConfig {
            additional_workspace_roots: None,
            provider_instance_id: "codex".into(),
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "m".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::ApprovalRequired,
            cwd,
            interaction_mode: None,
        },
        follow_up_mode: FollowUpMode::Followup,
        bot_work_kind: None,
        google_workspace_connectors: None,
    };

    mesh.b
        .host
        .store()
        .create(
            &bot_home_tid,
            make_bot_created(fake_home.to_str().unwrap().to_owned()),
        )
        .unwrap();
    mesh.b
        .host
        .store()
        .create(&bot_empty_tid, make_bot_created(String::new()))
        .unwrap();

    // A thread with a workspace: asking through it must not avoid the rule for the bot threads.
    let user_tid = ThreadId::new("user-with-ws");
    mesh.b
        .host
        .store()
        .create(
            &user_tid,
            ThreadCreated {
                kind: ThreadKind::User,
                bot_id: None,
                ..make_bot_created(media_dir.to_str().unwrap().to_owned())
            },
        )
        .unwrap();

    // Images that other live threads of machine B keep: one named by its exact path, one only by the
    // folder it is in, one not at all.
    let named_tid = ThreadId::new("their-named");
    let folder_tid = ThreadId::new("their-folder");
    for tid in [&named_tid, &folder_tid] {
        let store = mesh.b.host.store();
        store.create(tid, make_bot_created(String::new())).unwrap();
    }
    let b_threads = std::fs::canonicalize(mesh.b._dir.path())
        .unwrap()
        .join("threads");
    let their_named_png = b_threads.join("their-named/blobs/att_1.png");
    let their_unnamed_png = b_threads.join("their-named/blobs/att_2.png");
    let their_folder_png = b_threads.join("their-folder/blobs/att_1.png");
    let their_card_png = b_threads.join("their-named/card.png");
    for path in [
        &their_named_png,
        &their_unnamed_png,
        &their_folder_png,
        &their_card_png,
    ] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, VALID_PNG).unwrap();
    }

    // Video, audio and PDF that machine B's other thread keeps, and text under such names. All named.
    let their_documents = [
        (
            "report.pdf",
            "application/pdf",
            b"%PDF-1.7\n%ok\n".as_slice(),
        ),
        (
            "clip.mp4",
            "video/mp4",
            b"\0\0\0\x18ftypisom\0\0\0\0isomiso2",
        ),
        ("song.mp3", "audio/mpeg", b"ID3\x04\0\0\0\0\0\0"),
    ];
    let their_folders = ["blobs", "artifacts"].map(|area| b_threads.join("their-named").join(area));
    let mut document_links = String::new();
    for (their_folder, (name, _, bytes)) in their_folders
        .iter()
        .flat_map(|folder| their_documents.map(|document| (folder, document)))
    {
        std::fs::create_dir_all(their_folder).unwrap();
        for (file, bytes) in [
            (name.to_owned(), bytes),
            (format!("fake-{name}"), b"API_TOKEN=abc\n".as_slice()),
        ] {
            let path = their_folder.join(file);
            std::fs::write(&path, bytes).unwrap();
            document_links.push_str(&format!(" [file]({})", path.display()));
        }
        std::fs::write(their_folder.join(format!("unnamed-{name}")), bytes).unwrap();
    }

    let make_item = |tid: &ThreadId, n: u32, body: TurnItemBody| {
        LogEvent::ItemCompleted(Box::new(ItemCompleted {
            run_id: RunId::new("run-1"),
            item: TurnItem {
                id: ItemId::new(format!("item-{n}")),
                thread_id: tid.clone(),
                run_id: Some(RunId::new("run-1")),
                provider_thread_id: None,
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: n,
                status: TurnItemStatus::Completed,
                title: None,
                started_at: None,
                completed_at: None,
                updated_at: "2026-12-21T00:00:00Z".into(),
                body,
            },
            engine_locator: None,
            blob: None,
            full_item: None,
        }))
    };

    for tid in [&bot_home_tid, &bot_empty_tid, &user_tid] {
        mesh.b
            .host
            .store()
            .append(
                tid,
                vec![
                    make_item(
                        tid,
                        0,
                        TurnItemBody::UserMessage {
                            created_by: Actor::User,
                            creation_source: CreationSource::Web,
                            message_id: MessageId::new("u-1"),
                            sender_thread_id: None,
                            input_intent: UserMessageInputIntent::TurnStart,
                            text: format!("please show {}", user_only_png.display()),
                            attachments: vec![],
                        },
                    ),
                    make_item(
                        tid,
                        1,
                        TurnItemBody::AssistantMessage {
                            phase: Some(AssistantMessagePhase::FinalAnswer),
                            delivery: None,
                            message_id: MessageId::new("a-1"),
                            text: format!(
                                "Here is the shot: ![shot]({}) and folder [ref]({}). Also mentioned: `{}`, `{}`, `{}`, `{}`, `{}`, `{}`, and relative ![rel](rel-only.png). Theirs: ![a]({}), `{}`, folder `{}`.{document_links}",
                                assistant_png.display(),
                                ref_folder.display(),
                                secret_ssh_key.display(),
                                secret_ssh_png.display(),
                                secret_env.display(),
                                non_media_txt.display(),
                                non_media_hwp.display(),
                                fake_png.display(),
                                their_named_png.display(),
                                their_card_png.display(),
                                their_folder_png.parent().unwrap().display(),
                            ),
                            attachments: None,
                            streaming: false,
                        },
                    ),
                    make_item(
                        tid,
                        2,
                        TurnItemBody::DynamicTool {
                            tool_name: Some("screenshot".into()),
                            input: json!({ "path": tool_png.to_str().unwrap() }),
                            output: None,
                            output_omitted: Some(false),
                            tool_summary: Some(format!("saved `{}`", tool_png.display())),
                            output_meta: None,
                        },
                    ),
                ],
            )
            .unwrap();
    }

    // Mount Machine A's HTTP asset router so we also prove bytes stream end-to-end over the peer link.
    let a_assets_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a_assets_addr = a_assets_listener.local_addr().unwrap();
    let a_assets_app = goat2_host::assets::router(mesh.a.host.assets().unwrap());
    let a_assets_server =
        tokio::spawn(async move { axum::serve(a_assets_listener, a_assets_app).await.unwrap() });

    let fake_home_str = fake_home.to_str().unwrap();
    let mut ws = mesh.connect().await;

    // 1. Remote file read, listing, terminal, and Git MUST STILL be refused even when the thread
    //    has a non-empty default cwd (`$HOME`).
    for (req_id, frame) in [
        (
            "still-read",
            json!({
                "type": "workspace_read_file",
                "reqId": "still-read",
                "clientRequestId": "c-still-read",
                "cwd": fake_home_str,
                "relativePath": "some-folder/notes.txt",
                "threadId": bot_home_tid.as_str(),
                "machine": remote_machine()
            }),
        ),
        (
            "still-term",
            json!({
                "type": "terminal_open",
                "reqId": "still-term",
                "clientRequestId": "c-still-term",
                "threadId": bot_home_tid.as_str(),
                "cols": 80,
                "rows": 24,
                "machine": remote_machine()
            }),
        ),
        (
            "still-git",
            json!({
                "type": "git_status",
                "reqId": "still-git",
                "clientRequestId": "c-still-git",
                "cwd": fake_home_str,
                "threadId": bot_home_tid.as_str(),
                "machine": remote_machine()
            }),
        ),
    ] {
        send_json(&mut ws, frame).await;
        let reply = read_until(&mut ws, |v| {
            v["type"] == "command_result" && v["reqId"] == req_id
        })
        .await;
        assert_eq!(reply["ok"], false, "must still refuse {req_id}: {reply}");
        assert_eq!(
            reply["error"]["reason"], "workspace_path_outside_root",
            "expected workspace_path_outside_root for {req_id}: {reply}"
        );
    }

    // 2. Workspaceless bot thread ALLOWS `workspace_asset_url` for media explicitly named in
    //    assistant output (both absolute path and client-stripped relative path under `engine.cwd`),
    //    media named in tool output, and media inside a referenced folder.
    for (req_id, tid, cwd, rel_path) in [
        (
            "ok-assistant-abs",
            &bot_empty_tid,
            fake_home_str,
            assistant_png.to_str().unwrap(),
        ),
        (
            "ok-assistant-abs-with-home",
            &bot_home_tid,
            fake_home_str,
            assistant_png.to_str().unwrap(),
        ),
        (
            "ok-assistant-client-stripped",
            &bot_home_tid,
            fake_home_str,
            "some-folder/shot.png",
        ),
        (
            "ok-tool-abs",
            &bot_home_tid,
            fake_home_str,
            tool_png.to_str().unwrap(),
        ),
        (
            "ok-folder-child",
            &bot_home_tid,
            fake_home_str,
            folder_png.to_str().unwrap(),
        ),
        (
            "ok-their-image",
            &bot_home_tid,
            fake_home_str,
            their_named_png.to_str().unwrap(),
        ),
        (
            "ok-their-image-through-user-thread",
            &user_tid,
            media_dir.to_str().unwrap(),
            their_named_png.to_str().unwrap(),
        ),
    ] {
        send_json(
            &mut ws,
            json!({
                "type": "workspace_asset_url",
                "reqId": req_id,
                "clientRequestId": format!("c-{req_id}"),
                "cwd": cwd,
                "relativePath": rel_path,
                "threadId": tid.as_str(),
                "machine": remote_machine()
            }),
        )
        .await;
        let reply = read_until(&mut ws, |v| {
            v["type"] == "command_result" && v["reqId"] == req_id
        })
        .await;
        assert_eq!(
            reply["ok"], true,
            "expected referenced media to succeed for {req_id}: {reply}"
        );
        let url = reply["value"]["assetUrl"]["relativeUrl"]
            .as_str()
            .expect("relativeUrl");
        let resp = reqwest::get(format!("http://{a_assets_addr}{url}"))
            .await
            .unwrap();
        assert_eq!(resp.status(), 200, "HTTP serve failed for {req_id}");
        assert_eq!(resp.headers()["content-type"], "image/png");
        assert_eq!(resp.bytes().await.unwrap().as_ref(), VALID_PNG);
    }

    // Another thread's video, audio and PDF: the named ones open, text under such a name and files the
    // reply does not name are refused, through the bot thread and through a thread with a workspace.
    for (tid, cwd) in [
        (&bot_home_tid, fake_home_str),
        (&user_tid, media_dir.to_str().unwrap()),
    ] {
        for (their_folder, (name, content_type, bytes)) in their_folders
            .iter()
            .flat_map(|folder| their_documents.map(|document| (folder, document)))
        {
            let area = their_folder.file_name().unwrap().to_str().unwrap();
            for (prefix, opens) in [("", true), ("fake-", false), ("unnamed-", false)] {
                let req_id = format!("{}-{area}-{prefix}{name}", tid.as_str());
                send_json(
                    &mut ws,
                    json!({
                        "type": "workspace_asset_url",
                        "reqId": req_id,
                        "clientRequestId": format!("c-{req_id}"),
                        "cwd": cwd,
                        "relativePath": their_folder.join(format!("{prefix}{name}")).to_str().unwrap(),
                        "threadId": tid.as_str(),
                        "machine": remote_machine()
                    }),
                )
                .await;
                let reply = read_until(&mut ws, |v| {
                    v["type"] == "command_result" && v["reqId"] == req_id.as_str()
                })
                .await;
                assert_eq!(reply["ok"], opens, "{req_id}: {reply}");
                if !opens {
                    assert_eq!(reply["error"]["reason"], "workspace_path_outside_root");
                    continue;
                }
                let url = reply["value"]["assetUrl"]["relativeUrl"].as_str().unwrap();
                let resp = reqwest::get(format!("http://{a_assets_addr}{url}"))
                    .await
                    .unwrap();
                assert_eq!(resp.status(), 200, "{req_id}");
                assert_eq!(resp.headers()["content-type"], content_type);
                assert_eq!(resp.bytes().await.unwrap().as_ref(), bytes);
            }
        }
    }

    // 3. Workspaceless bot thread REFUSES unreferenced images, user-message-only paths, secrets,
    //    non-media files, fake media, relative paths without a matching cwd/reference, traversal,
    //    and symlink escapes.
    let traversal_abs = format!("{}/../some-folder/shot.png", ref_folder.display());
    for (req_id, tid, cwd, rel_path, expected_reason) in [
        (
            "deny-unreferenced-abs",
            &bot_home_tid,
            fake_home_str,
            unreferenced_png.to_str().unwrap(),
            "workspace_path_outside_root",
        ),
        (
            "deny-unreferenced-rel",
            &bot_home_tid,
            fake_home_str,
            "some-folder/unreferenced.png",
            "workspace_path_outside_root",
        ),
        (
            "deny-user-only-ref",
            &bot_home_tid,
            fake_home_str,
            user_only_png.to_str().unwrap(),
            "workspace_path_outside_root",
        ),
        (
            "deny-relative-only-ref",
            &bot_home_tid,
            fake_home_str,
            "rel-only.png",
            "workspace_path_outside_root",
        ),
        (
            "deny-relative-empty-cwd",
            &bot_empty_tid,
            fake_home_str,
            "some-folder/shot.png",
            "workspace_path_outside_root",
        ),
        (
            "deny-relative-wrong-cwd",
            &bot_home_tid,
            other_dir.to_str().unwrap(),
            "tool-shot.png",
            "workspace_path_outside_root",
        ),
        (
            "deny-secret-ssh-tilde",
            &bot_home_tid,
            fake_home_str,
            "~/.ssh/id_rsa",
            "sensitive_path_blocked",
        ),
        (
            "deny-secret-ssh-key",
            &bot_home_tid,
            fake_home_str,
            secret_ssh_key.to_str().unwrap(),
            "sensitive_path_blocked",
        ),
        (
            "deny-secret-ssh-png",
            &bot_home_tid,
            fake_home_str,
            secret_ssh_png.to_str().unwrap(),
            "sensitive_path_blocked",
        ),
        (
            "deny-secret-env",
            &bot_home_tid,
            fake_home_str,
            secret_env.to_str().unwrap(),
            "sensitive_path_blocked",
        ),
        (
            "deny-non-media-txt",
            &bot_home_tid,
            fake_home_str,
            non_media_txt.to_str().unwrap(),
            "workspace_path_outside_root",
        ),
        (
            "deny-non-media-hwp",
            &bot_home_tid,
            fake_home_str,
            non_media_hwp.to_str().unwrap(),
            "workspace_path_outside_root",
        ),
        (
            "deny-fake-png",
            &bot_home_tid,
            fake_home_str,
            fake_png.to_str().unwrap(),
            "unsupported_media",
        ),
        (
            "deny-traversal-rel",
            &bot_home_tid,
            fake_home_str,
            "../other/tool-shot.png",
            "workspace_path_outside_root",
        ),
        (
            "deny-traversal-abs",
            &bot_home_tid,
            fake_home_str,
            traversal_abs.as_str(),
            "workspace_path_outside_root",
        ),
        (
            "deny-their-unnamed",
            &bot_home_tid,
            fake_home_str,
            their_unnamed_png.to_str().unwrap(),
            "workspace_path_outside_root",
        ),
        (
            "deny-their-folder-only",
            &bot_home_tid,
            fake_home_str,
            their_folder_png.to_str().unwrap(),
            "workspace_path_outside_root",
        ),
        (
            "deny-their-card",
            &bot_home_tid,
            fake_home_str,
            their_card_png.to_str().unwrap(),
            "workspace_path_outside_root",
        ),
        (
            "deny-their-unnamed-through-user-thread",
            &user_tid,
            media_dir.to_str().unwrap(),
            their_unnamed_png.to_str().unwrap(),
            "workspace_path_outside_root",
        ),
        (
            "deny-their-folder-only-through-user-thread",
            &user_tid,
            media_dir.to_str().unwrap(),
            their_folder_png.to_str().unwrap(),
            "workspace_path_outside_root",
        ),
        (
            "deny-symlink-escape",
            &bot_home_tid,
            fake_home_str,
            escaped_symlink_png.to_str().unwrap(),
            "resolved_path_outside_root",
        ),
    ] {
        send_json(
            &mut ws,
            json!({
                "type": "workspace_asset_url",
                "reqId": req_id,
                "clientRequestId": format!("c-{req_id}"),
                "cwd": cwd,
                "relativePath": rel_path,
                "threadId": tid.as_str(),
                "machine": remote_machine()
            }),
        )
        .await;
        let reply = read_until(&mut ws, |v| {
            v["type"] == "command_result" && v["reqId"] == req_id
        })
        .await;
        assert_eq!(reply["ok"], false, "must refuse {req_id}: {reply}");
        assert_eq!(
            reply["error"]["reason"], expected_reason,
            "expected {expected_reason} for {req_id}: {reply}"
        );
    }

    a_assets_server.abort();
    mesh.close().await;
}

#[cfg(unix)]
#[tokio::test]
async fn standalone_remote_terminal_input_before_subscribe_routes_via_rpc() {
    let mesh = Mesh::new(true).await;
    let ws_a = tempfile::tempdir().unwrap();
    let ws_b = tempfile::tempdir().unwrap();
    let remote_tid = start_thread_in(&mesh.b.host, ws_a.path()).await;
    let other_tid = start_thread_in(&mesh.b.host, ws_b.path()).await;

    let mut ws = mesh.connect().await;

    send_json(
        &mut ws,
        json!({
            "type": "terminal_open",
            "reqId": "standalone-open",
            "clientRequestId": "c-standalone-open",
            "threadId": remote_tid.as_str(),
            "cols": 80,
            "rows": 24,
            "machine": remote_machine()
        }),
    )
    .await;
    let opened = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "standalone-open"
    })
    .await;
    assert_eq!(opened["ok"], true, "{opened}");
    let term_id = opened["value"]["terminal"]["terminalId"]
        .as_str()
        .unwrap()
        .to_owned();

    // Send input and resize BEFORE calling subscribe_terminal (no panel_stream open yet).
    send_json(
        &mut ws,
        json!({
            "type": "terminal_input",
            "terminalId": term_id,
            "data": "echo early\n",
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    send_json(
        &mut ws,
        json!({
            "type": "terminal_resize",
            "terminalId": term_id,
            "cols": 110,
            "rows": 35,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;

    let delivered = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let log = mesh.b.core.as_ref().unwrap().log();
            let has_input = log
                .iter()
                .any(|entry| entry == &format!("input {term_id} echo early\n"));
            let has_resize = log
                .iter()
                .any(|entry| entry == &format!("resize {term_id} 110x35"));
            if has_input && has_resize {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("standalone remote terminal input/resize never reached Host B via /mesh/rpc");
    assert!(delivered);

    // Cross-thread standalone terminal_input must be refused and emit terminal_error.
    send_json(
        &mut ws,
        json!({
            "type": "terminal_input",
            "terminalId": term_id,
            "data": "should-not-deliver\n",
            "threadId": other_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let denied = read_until(&mut ws, |v| {
        v["type"] == "error" && v["code"] == "terminal_error"
    })
    .await;
    assert!(
        denied["message"]
            .as_str()
            .unwrap_or_default()
            .contains(&term_id),
        "{denied}"
    );
    assert!(
        !mesh
            .b
            .core
            .as_ref()
            .unwrap()
            .log()
            .iter()
            .any(|entry| entry.contains("should-not-deliver")),
        "cross-thread standalone input must not reach terminal"
    );

    mesh.close().await;
}

#[cfg(unix)]
#[tokio::test]
async fn remote_panel_refuses_symlink_cwd_escape_and_parent_git_repo_above_workspace() {
    let mesh = Mesh::new(true).await;
    let outer_repo = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
        .join(".cache/goat2/scratch/pr_host_methods/review_peer_boundary");
    if outer_repo.exists() {
        std::fs::remove_dir_all(&outer_repo).unwrap();
    }
    std::fs::create_dir_all(&outer_repo).unwrap();
    git(outer_repo.as_path(), &["init", "-q", "-b", "main"]);
    std::fs::write(outer_repo.as_path().join("outer.txt"), "parent\n").unwrap();
    let sub_ws = outer_repo.as_path().join("sub");
    std::fs::create_dir_all(&sub_ws).unwrap();
    std::fs::write(sub_ws.join("inside.txt"), "inside\n").unwrap();
    git(outer_repo.as_path(), &["add", "."]);
    git(
        outer_repo.as_path(),
        &["commit", "-q", "-m", "initial outer"],
    );
    let head_before = git(outer_repo.as_path(), &["rev-parse", "HEAD"]);

    let outside_dir = tempfile::tempdir().unwrap();
    std::fs::write(outside_dir.path().join("secret.txt"), "secret\n").unwrap();
    let escape_link = sub_ws.join("escape");
    std::os::unix::fs::symlink(outside_dir.path(), &escape_link).unwrap();

    // Thread's authorized workspace is strictly `outer_repo/sub`.
    let sub_tid = start_thread_in(&mesh.b.host, &sub_ws).await;
    let escape_str = escape_link.to_str().unwrap();
    let sub_str = sub_ws.to_str().unwrap();
    let mut ws = mesh.connect().await;

    // 1. Symlink cwd escape under sub/escape -> outside_dir is refused for Files and Terminal.
    send_json(
        &mut ws,
        json!({
            "type": "workspace_list_entries",
            "reqId": "sym-list",
            "clientRequestId": "c-sym-list",
            "cwd": escape_str,
            "directoryPath": "",
            "threadId": sub_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let sym_list = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "sym-list"
    })
    .await;
    assert_eq!(sym_list["ok"], false, "{sym_list}");
    assert_eq!(sym_list["error"]["reason"], "not_allowed", "{sym_list}");

    send_json(
        &mut ws,
        json!({
            "type": "terminal_open",
            "reqId": "sym-term",
            "clientRequestId": "c-sym-term",
            "threadId": sub_tid.as_str(),
            "cwd": escape_str,
            "cols": 80,
            "rows": 24,
            "machine": remote_machine()
        }),
    )
    .await;
    let sym_term = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "sym-term"
    })
    .await;
    assert_eq!(sym_term["ok"], false, "{sym_term}");
    assert_eq!(sym_term["error"]["reason"], "not_allowed", "{sym_term}");
    assert!(mesh.b.core.as_ref().unwrap().run_envs().is_empty());

    // 2. Git operations in `sub` must refuse because the discovered repo root (`outer_repo`)
    // is ABOVE the thread's authorized workspace (`outer_repo/sub`).
    send_json(
        &mut ws,
        json!({
            "type": "git_create_branch",
            "reqId": "parent-git-branch",
            "clientRequestId": "c-parent-git-branch",
            "cwd": sub_str,
            "branch": "escape-branch",
            "checkout": true,
            "threadId": sub_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let git_br = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "parent-git-branch"
    })
    .await;
    assert_eq!(git_br["ok"], false, "{git_br}");
    assert_eq!(git_br["error"]["reason"], "not_allowed", "{git_br}");
    assert_eq!(
        git(outer_repo.as_path(), &["branch", "--show-current"]),
        "main"
    );
    assert_eq!(
        git(outer_repo.as_path(), &["rev-parse", "HEAD"]),
        head_before
    );

    send_json(&mut ws, json!({"type":"git_prepare_pull_request_thread", "reqId":"parent-pr-local", "clientRequestId":"c-parent-pr-local", "cwd":sub_str, "threadId":sub_tid.as_str(), "reference":{"host":"github.com","repository":"owner/repo","number":7}, "mode":"local", "machine":remote_machine()})).await;
    let checkout = read_until(&mut ws, |v| v["reqId"] == "parent-pr-local").await;
    assert_eq!(checkout["error"]["reason"], "not_allowed", "{checkout}");
    assert_eq!(
        git(outer_repo.as_path(), &["rev-parse", "HEAD"]),
        head_before
    );

    send_json(
        &mut ws,
        json!({
            "type": "list_refs",
            "reqId": "parent-list-refs",
            "clientRequestId": "c-parent-list-refs",
            "cwd": sub_str,
            "threadId": sub_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let refs = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "parent-list-refs"
    })
    .await;
    assert_eq!(refs["ok"], false, "{refs}");
    assert_eq!(refs["error"]["reason"], "not_allowed", "{refs}");

    // 3. Remote Changes (`vcs_diff` across staged/unstaged/uncommitted and `vcs_patch`) must
    // ALSO refuse when the thread's workspace sits inside a parent git repo above `canonical_root` (R2-P1-3).
    for scope in ["staged", "unstaged", "uncommitted"] {
        let req_id = format!("parent-vcs-diff-{scope}");
        send_json(
            &mut ws,
            json!({
                "type": "vcs_diff",
                "reqId": req_id,
                "threadId": sub_tid.as_str(),
                "scope": scope,
                "machine": remote_machine()
            }),
        )
        .await;
        let diff_err = read_until(&mut ws, |v| v["type"] == "error" && v["reqId"] == req_id).await;
        assert_eq!(diff_err["code"], "not_allowed", "{diff_err}");
    }

    send_json(
        &mut ws,
        json!({
            "type": "vcs_patch",
            "reqId": "parent-vcs-patch",
            "threadId": sub_tid.as_str(),
            "from": head_before,
            "to": head_before,
            "paths": ["README.md"],
            "machine": remote_machine()
        }),
    )
    .await;
    let patch_err = read_until(&mut ws, |v| {
        v["type"] == "error" && v["reqId"] == "parent-vcs-patch"
    })
    .await;
    assert_eq!(patch_err["code"], "not_allowed", "{patch_err}");

    send_json(
        &mut ws,
        json!({
            "type": "vcs_diff_file_contents",
            "reqId": "parent-vcs-fc",
            "threadId": sub_tid.as_str(),
            "from": head_before,
            "to": head_before,
            "oldPath": "README.md",
            "newPath": "README.md",
            "changeType": "change",
            "machine": remote_machine()
        }),
    )
    .await;
    let fc_err = read_until(&mut ws, |v| {
        v["type"] == "error" && v["reqId"] == "parent-vcs-fc"
    })
    .await;
    assert_eq!(fc_err["code"], "not_allowed", "{fc_err}");

    mesh.close().await;
}

#[cfg(unix)]
#[tokio::test]
async fn remote_terminal_restart_refuses_escaped_saved_cwd() {
    let mesh = Mesh::new(true).await;
    let ws_dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let sub_target = ws_dir.path().join("child");
    std::fs::create_dir(&sub_target).unwrap();
    let remote_tid = start_thread_in(&mesh.b.host, ws_dir.path()).await;
    let mut ws = mesh.connect().await;

    // Open terminal inside the authorized child directory first.
    send_json(
        &mut ws,
        json!({
            "type": "terminal_open",
            "reqId": "rst-open",
            "clientRequestId": "c-rst-open",
            "threadId": remote_tid.as_str(),
            "cwd": sub_target.to_str().unwrap(),
            "cols": 80,
            "rows": 24,
            "machine": remote_machine()
        }),
    )
    .await;
    let opened = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "rst-open"
    })
    .await;
    assert_eq!(opened["ok"], true, "{opened}");
    let term_id = opened["value"]["terminal"]["terminalId"]
        .as_str()
        .unwrap()
        .to_owned();

    // Now replace `child` with a symlink pointing outside the thread's workspace!
    std::fs::remove_dir(&sub_target).unwrap();
    std::os::unix::fs::symlink(outside.path(), &sub_target).unwrap();

    // Remote `terminal_restart` must validate the terminal record's saved CWD and refuse BEFORE closing/reopening.
    send_json(
        &mut ws,
        json!({
            "type": "terminal_restart",
            "reqId": "rst-escape",
            "clientRequestId": "c-rst-escape",
            "terminalId": term_id,
            "cols": 80,
            "rows": 24,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let rst = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "rst-escape"
    })
    .await;
    assert_eq!(rst["ok"], false, "{rst}");
    assert_eq!(rst["error"]["reason"], "not_allowed", "{rst}");
    // Original terminal was never closed or relaunched.
    let log = mesh.b.core.as_ref().unwrap().log();
    assert!(
        !log.iter()
            .any(|entry| entry.contains("rm ") || entry.contains("kill ")),
        "refused restart must not close original terminal: {log:?}"
    );

    mesh.close().await;
}

#[tokio::test]
async fn n7_threadless_remote_list_refs_routes_over_real_ui_ws() {
    let mesh = Mesh::new(false).await;
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(repo.path().join("README.md"), "hello\n").unwrap();
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-q", "-m", "initial"]);
    git(repo.path(), &["checkout", "-q", "-b", "n7-base-branch"]);
    git(repo.path(), &["checkout", "-q", "main"]);
    let mut ws = mesh.connect().await;

    // P0-1 confinement: threadless remote `list_refs` refuses unregistered paths on Host B.
    send_json(
        &mut ws,
        json!({
            "type": "list_refs",
            "reqId": "n7-refs-unregistered",
            "clientRequestId": "c-n7-refs-unregistered",
            "cwd": repo.path().to_str().unwrap(),
            "machine": remote_machine()
        }),
    )
    .await;
    let denied = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "n7-refs-unregistered"
    })
    .await;
    assert_eq!(denied["ok"], false, "{denied}");
    assert_eq!(denied["error"]["code"], "permission_denied", "{denied}");
    assert_eq!(denied["error"]["reason"], "not_allowed", "{denied}");

    // Register the remote repository as a project on Host B, matching the real UI flow where
    // `NewThreadToolbar` only enables remote worktree `list_refs` for registered projects
    // returned by `UiNewThreadOptions`.
    mesh.b
        .host
        .command(ClientFrame::CreateProject {
            req_id: "reg-n7-repo".into(),
            client_request_id: "reg-n7-repo".into(),
            title: goat2_contracts::ProjectText::parse("n7-repo").unwrap(),
            workspace_root: Some(
                goat2_contracts::ProjectText::parse(&repo.path().to_string_lossy()).unwrap(),
            ),
            create_workspace_root_if_missing: None,
            default_model_selection: None,
            scripts: None,
            machine: None,
        })
        .await
        .unwrap();

    // N7 remote worktree base picker sends `list_refs` with `machine` and NO `threadId`.
    send_json(
        &mut ws,
        json!({
            "type": "list_refs",
            "reqId": "n7-refs",
            "clientRequestId": "c-n7-refs",
            "cwd": repo.path().to_str().unwrap(),
            "machine": remote_machine()
        }),
    )
    .await;
    let reply = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "n7-refs"
    })
    .await;
    assert_eq!(reply["ok"], true, "{reply}");
    let refs = reply["value"]["listRefs"]["refs"]
        .as_array()
        .expect("listRefs.refs array");
    assert!(
        refs.iter().any(|r| r["name"] == "n7-base-branch"),
        "expected remote branch from Host B, got: {reply}"
    );

    mesh.close().await;
}

#[cfg(unix)]
#[tokio::test]
async fn revoking_peer_discards_queued_terminal_input_before_pty() {
    let mesh = Mesh::new(true).await;
    let ws_dir = tempfile::tempdir().unwrap();
    let remote_tid = start_thread_in(&mesh.b.host, ws_dir.path()).await;
    let mut ws = mesh.connect().await;

    send_json(
        &mut ws,
        json!({
            "type": "terminal_open",
            "reqId": "rev-open",
            "clientRequestId": "c-rev-open",
            "threadId": remote_tid.as_str(),
            "cols": 80,
            "rows": 24,
            "machine": remote_machine()
        }),
    )
    .await;
    let opened = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "rev-open"
    })
    .await;
    assert_eq!(opened["ok"], true, "{opened}");
    let term_id = opened["value"]["terminal"]["terminalId"]
        .as_str()
        .unwrap()
        .to_owned();

    send_json(
        &mut ws,
        json!({
            "type": "subscribe_terminal",
            "subId": "rev-sub",
            "terminalId": term_id,
            "cols": 80,
            "rows": 24,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    send_json(
        &mut ws,
        json!({
            "type": "terminal_input",
            "terminalId": term_id,
            "data": "before-revoke\n",
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if mesh
                .b
                .core
                .as_ref()
                .unwrap()
                .log()
                .iter()
                .any(|e| e == &format!("input {term_id} before-revoke\n"))
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("initial input before revocation should reach Host B PTY");

    // Revoke peer membership while the panel stream is active, then immediately send input.
    mesh.access.revoke_member("node-a");
    for i in 0..8 {
        send_json(
            &mut ws,
            json!({
                "type": "terminal_input",
                "terminalId": term_id,
                "data": format!("after-revoke-{i}\n"),
                "threadId": remote_tid.as_str(),
                "machine": remote_machine()
            }),
        )
        .await;
    }

    let closed = read_until(&mut ws, |v| v["type"] == "error" && v["subId"] == "rev-sub").await;
    assert_eq!(closed["code"], "remote_unreachable", "{closed}");

    tokio::time::sleep(Duration::from_millis(100)).await;
    let log = mesh.b.core.as_ref().unwrap().log();
    assert!(
        !log.iter().any(|entry| entry.contains("after-revoke-")),
        "queued input sent after peer revocation must never reach PTY: {log:?}"
    );

    mesh.close().await;
}

#[cfg(unix)]
#[tokio::test]
async fn remote_git_run_action_streams_live_hook_progress_before_command_result() {
    use std::os::unix::fs::PermissionsExt;

    let mesh = Mesh::new(false).await;
    let remote_repo = tempfile::tempdir().unwrap();
    git(remote_repo.path(), &["init", "-q", "-b", "main"]);
    git(remote_repo.path(), &["config", "user.name", "Test User"]);
    git(
        remote_repo.path(),
        &["config", "user.email", "test@example.com"],
    );
    std::fs::write(remote_repo.path().join("README.md"), "base\n").unwrap();
    git(remote_repo.path(), &["add", "."]);
    git(remote_repo.path(), &["commit", "-q", "-m", "initial"]);

    let remote_cwd = remote_repo.path().to_string_lossy().into_owned();
    let remote_tid = start_thread_in(&mesh.b.host, remote_repo.path()).await;

    // Install a gate-synchronized pre-commit hook on Host B (AGENTS.md fake-child rule).
    let gate_dir = tempfile::tempdir().unwrap();
    let release_file = gate_dir.path().join("release");
    let hook_path = remote_repo
        .path()
        .join(".git")
        .join("hooks")
        .join("pre-commit");
    let hook_script = format!(
        "#!/bin/sh\nprintf 'remote-hook-line-1\\n' >&2\nwhile [ ! -f '{}' ]; do sleep 0.02; done\nprintf 'remote-hook-done\\n' >&2\nexit 0\n",
        release_file.display()
    );
    std::fs::write(&hook_path, hook_script).unwrap();
    let mut perms = std::fs::metadata(&hook_path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&hook_path, perms).unwrap();
    std::fs::write(
        remote_repo.path().join("remote_hooked.txt"),
        "hello remote hook\n",
    )
    .unwrap();

    let mut ws = mesh.connect().await;
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "reqId": "g-remote-hook",
            "clientRequestId": "gc-remote-hook",
            "cwd": remote_cwd,
            "action": "commit",
            "commitMessage": "Remote hooked commit",
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;

    // Live progress frames with machine = device-b must arrive BEFORE the hook is released.
    let mut saw_phase = false;
    let mut saw_hook_started = false;
    let mut saw_line1 = false;
    while !(saw_phase && saw_hook_started && saw_line1) {
        let frame = read_until(&mut ws, |v| v["reqId"] == "g-remote-hook").await;
        assert_eq!(
            frame["type"], "git_action_progress",
            "expected live remote git_action_progress while hook is blocked, got {frame}"
        );
        assert_eq!(frame["machine"]["nodeId"], "device-b", "{frame}");
        match frame["event"]["kind"].as_str() {
            Some("phase_started") if frame["event"]["label"] == "Committing..." => saw_phase = true,
            Some("hook_started") if frame["event"]["hookName"] == "pre-commit" => {
                saw_hook_started = true
            }
            Some("hook_output") if frame["event"]["text"] == "remote-hook-line-1" => {
                saw_line1 = true
            }
            _ => {}
        }
    }

    // Release Host B's hook -> verify hook_finished precedes command_result.
    std::fs::write(&release_file, "go").unwrap();
    let mut saw_done = false;
    let mut saw_hook_finished = false;
    let result = loop {
        let frame = read_until(&mut ws, |v| v["reqId"] == "g-remote-hook").await;
        if frame["type"] == "command_result" {
            break frame;
        }
        assert_eq!(frame["type"], "git_action_progress", "{frame}");
        assert_eq!(frame["machine"]["nodeId"], "device-b", "{frame}");
        match frame["event"]["kind"].as_str() {
            Some("hook_output") if frame["event"]["text"] == "remote-hook-done" => saw_done = true,
            Some("hook_finished")
                if frame["event"]["hookName"] == "pre-commit"
                    && frame["event"]["exitCode"] == 0 =>
            {
                saw_hook_finished = true
            }
            _ => {}
        }
    };
    assert!(saw_done, "missed remote-hook-done before command_result");
    assert!(
        saw_hook_finished,
        "missed remote hook_finished before command_result"
    );
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["value"]["gitAction"]["commit"]["status"], "created");

    mesh.close().await;
}

#[cfg(unix)]
#[tokio::test]
async fn remote_git_run_action_peer_drop_after_mutation_starts_returns_unknown_outcome() {
    use std::os::unix::fs::PermissionsExt;

    let mesh = Mesh::new(false).await;
    let remote_repo = tempfile::tempdir().unwrap();
    git(remote_repo.path(), &["init", "-q", "-b", "main"]);
    git(remote_repo.path(), &["config", "user.name", "Test User"]);
    git(
        remote_repo.path(),
        &["config", "user.email", "test@example.com"],
    );
    std::fs::write(remote_repo.path().join("README.md"), "base\n").unwrap();
    git(remote_repo.path(), &["add", "."]);
    git(remote_repo.path(), &["commit", "-q", "-m", "initial"]);

    let remote_cwd = remote_repo.path().to_string_lossy().into_owned();
    let remote_tid = start_thread_in(&mesh.b.host, remote_repo.path()).await;

    let gate_dir = tempfile::tempdir().unwrap();
    let release_file = gate_dir.path().join("release");
    let hook_path = remote_repo
        .path()
        .join(".git")
        .join("hooks")
        .join("pre-commit");
    std::fs::write(
        &hook_path,
        format!(
            "#!/bin/sh\nwhile [ ! -f '{}' ]; do sleep 0.02; done\nexit 0\n",
            release_file.display()
        ),
    )
    .unwrap();
    let mut perms = std::fs::metadata(&hook_path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&hook_path, perms).unwrap();
    std::fs::write(remote_repo.path().join("mid_drop.txt"), "data\n").unwrap();

    let mut ws = mesh.connect().await;
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "reqId": "g-mid-drop",
            "clientRequestId": "gc-mid-drop",
            "cwd": remote_cwd,
            "action": "commit",
            "commitMessage": "Remote mid-action drop commit",
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;

    // Wait until Host B's hook has actually started (mutation admitted!).
    loop {
        let frame = read_until(&mut ws, |v| v["reqId"] == "g-mid-drop").await;
        assert_eq!(frame["type"], "git_action_progress", "{frame}");
        if frame["event"]["kind"] == "hook_started" && frame["event"]["hookName"] == "pre-commit" {
            break;
        }
    }

    // Revoke peer mid-action -> stream drops, caller MUST see non-retryable unknown_outcome.
    mesh.access.revoke_member("node-a");
    let err_frame = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "g-mid-drop"
    })
    .await;
    assert_eq!(err_frame["ok"], false, "{err_frame}");
    assert_eq!(
        err_frame["error"]["reason"], "unknown_outcome",
        "{err_frame}"
    );
    assert_eq!(err_frame["error"]["retryable"], false, "{err_frame}");

    // Release Host B's already-admitted hook and verify the commit finishes cleanly.
    std::fs::write(&release_file, "go").unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if git(remote_repo.path(), &["log", "-1", "--pretty=%s"]).trim()
                == "Remote mid-action drop commit"
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("already-admitted commit should finish cleanly on Host B");

    mesh.close().await;
}

#[tokio::test]
async fn remote_subscribe_vcs_status_branch_and_refresh_upstream_stream_live() {
    let mesh = Mesh::new(false).await;
    let tmp = tempfile::tempdir().unwrap();
    let bare = tmp.path().join("origin.git");
    let remote_repo = tmp.path().join("work");
    let peer_clone = tmp.path().join("peer");
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-q", "-b", "main"]);
    git(
        tmp.path(),
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            remote_repo.to_str().unwrap(),
        ],
    );
    git(&remote_repo, &["config", "user.name", "Test User"]);
    git(&remote_repo, &["config", "user.email", "test@example.com"]);
    std::fs::create_dir_all(remote_repo.join("src/sub")).unwrap();
    std::fs::write(remote_repo.join("src/sub/app.txt"), "v1\n").unwrap();
    git(&remote_repo, &["add", "."]);
    git(&remote_repo, &["commit", "-q", "-m", "initial"]);
    git(&remote_repo, &["push", "-q", "-u", "origin", "main"]);

    git(
        tmp.path(),
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            peer_clone.to_str().unwrap(),
        ],
    );
    git(&peer_clone, &["config", "user.name", "Peer"]);
    git(&peer_clone, &["config", "user.email", "peer@example.com"]);

    let remote_cwd = remote_repo.to_string_lossy().into_owned();
    let remote_tid = start_thread_in(&mesh.b.host, &remote_repo).await;
    let mut ws = mesh.connect().await;

    // 1. Remote subscribe_vcs_status without threadId fails closed.
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_vcs_status",
            "subId": "remote-vcs-notid",
            "cwd": remote_cwd,
            "machine": remote_machine()
        }),
    )
    .await;
    let err = read_until(&mut ws, |v| {
        v["type"] == "error" && v["subId"] == "remote-vcs-notid"
    })
    .await;
    assert_eq!(err["code"], "bad_frame", "{err}");

    // 2. Remote subscribe_vcs_status & subscribe_vcs_branch with threadId stream initial snapshots stamped with device-b.
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_vcs_status",
            "subId": "remote-vcs-status",
            "cwd": remote_cwd,
            "threadId": remote_tid.as_str(),
            "includeBranchChanges": true,
            "machine": remote_machine()
        }),
    )
    .await;
    let init_status = read_until(&mut ws, |v| {
        v["type"] == "vcs_status_changed" && v["subId"] == "remote-vcs-status"
    })
    .await;
    assert_eq!(
        init_status["machine"]["nodeId"], "device-b",
        "{init_status}"
    );
    let initial_revision = init_status["revision"].as_u64().unwrap();
    assert_eq!(init_status["status"]["hasWorkingTreeChanges"], false);

    send_json(
        &mut ws,
        json!({
            "type": "subscribe_vcs_branch",
            "subId": "remote-vcs-branch",
            "cwd": remote_cwd,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let init_branch = read_until(&mut ws, |v| {
        v["type"] == "vcs_branch_changed" && v["subId"] == "remote-vcs-branch"
    })
    .await;
    assert_eq!(
        init_branch["machine"]["nodeId"], "device-b",
        "{init_branch}"
    );
    assert_eq!(init_branch["refName"], "main", "{init_branch}");

    let rev1 = vcs_ready::wait_live(
        &mut ws,
        &remote_repo,
        "src/sub/app.txt",
        "remote-vcs-status",
        "remote-vcs-branch",
    )
    .await;
    assert!(rev1 > initial_revision);

    // 3. Edit nested subdir file on Host B -> Host A receives live vcs_status_changed!
    std::fs::write(remote_repo.join("src/sub/app.txt"), "v2\n").unwrap();
    let edited = read_until(&mut ws, |v| {
        v["type"] == "vcs_status_changed"
            && v["subId"] == "remote-vcs-status"
            && v["revision"].as_u64().unwrap_or(0) > rev1
            && v["status"]["hasWorkingTreeChanges"] == true
    })
    .await;
    assert_eq!(edited["machine"]["nodeId"], "device-b", "{edited}");

    // 4. Push commit from peer to bare origin -> Host A calls remote vcs_refresh_upstream -> behindCount == 1!
    std::fs::write(peer_clone.join("pushed.txt"), "remote push\n").unwrap();
    git(&peer_clone, &["add", "."]);
    git(&peer_clone, &["commit", "-q", "-m", "upstream push"]);
    git(&peer_clone, &["push", "-q", "origin", "main"]);

    send_json(
        &mut ws,
        json!({
            "type": "vcs_refresh_upstream",
            "reqId": "remote-refresh-up",
            "clientRequestId": "cid-remote-refresh-up",
            "cwd": remote_cwd,
            "threadId": remote_tid.as_str(),
            "includeBranchChanges": true,
            "machine": remote_machine()
        }),
    )
    .await;
    let refreshed = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "remote-refresh-up"
    })
    .await;
    assert_eq!(refreshed["ok"], true, "{refreshed}");
    assert_eq!(
        refreshed["value"]["gitStatus"]["behindCount"], 1,
        "{refreshed}"
    );

    // 5. CLI branch switch on Host B -> Host A receives live vcs_branch_changed!
    git(&remote_repo, &["checkout", "-q", "-b", "feat/remote-live"]);
    let branch_upd = read_until(&mut ws, |v| {
        v["type"] == "vcs_branch_changed"
            && v["subId"] == "remote-vcs-branch"
            && v["refName"] == "feat/remote-live"
    })
    .await;
    assert_eq!(branch_upd["machine"]["nodeId"], "device-b", "{branch_upd}");

    mesh.close().await;
}

#[tokio::test]
async fn peer_linked_pr_read_only_discloses_authorized_thread() {
    let mesh = Mesh::new(false).await;
    let project_a = tempfile::tempdir().unwrap();
    let project_b = tempfile::tempdir().unwrap();
    for path in [project_a.path(), project_b.path()] {
        git(path, &["init", "-q"]);
    }
    let mut threads: Vec<(ThreadId, goat2_contracts::ProjectId)> = Vec::new();
    for (index, cwd) in [project_a.path(), project_b.path(), project_b.path()]
        .into_iter()
        .enumerate()
    {
        let project_id = if index == 2 {
            threads[1].1.clone()
        } else {
            mesh.b
                .host
                .command(ClientFrame::CreateProject {
                    req_id: format!("project-{index}"),
                    client_request_id: format!("project-{index}"),
                    title: goat2_contracts::ProjectText::parse(&format!("Project {index}"))
                        .unwrap(),
                    workspace_root: Some(
                        goat2_contracts::ProjectText::parse(&cwd.to_string_lossy()).unwrap(),
                    ),
                    create_workspace_root_if_missing: None,
                    default_model_selection: None,
                    scripts: None,
                    machine: None,
                })
                .await
                .unwrap()
                .project_created
                .unwrap()
                .project
                .id
        };
        let thread_id = mesh
            .b
            .host
            .command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                req_id: format!("start-{index}"),
                client_request_id: format!("start-{index}"),
                kind: ThreadKind::User,
                title: Some(format!("Thread {index}")),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "m".into(),
                    options: None,
                }),
                runtime_mode: None,
                cwd: Some(cwd.to_string_lossy().into_owned()),
                project_id: Some(project_id.clone()),
                workspace_strategy: None,
                text: None,
                mode: None,
                attachments: None,
                context_records: None,
                machine: None,
                interaction_mode: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();
        let summary = serde_json::from_value(json!({"host":"github.com","repository":"owner/repo","number":42,"url":"https://github.com/owner/repo/pull/42","state":"open","title":"PR","headBranch":"head","baseBranch":"main","isDraft":false,"updatedAt":null,"syncedAt":"2026-12-01T08:00:00Z"})).unwrap();
        mesh.b
            .host
            .forge()
            .link_thread_pr(thread_id.clone(), cwd.to_path_buf(), summary);
        threads.push((thread_id, project_id));
    }
    mesh.b
        .host
        .command(ClientFrame::ArchiveThread {
            machine: None,
            req_id: "archive".into(),
            client_request_id: "archive".into(),
            thread_id: threads[2].0.clone(),
            archived: true,
        })
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let local_app = router(Arc::new(mesh.b.host.clone()));
    let local_server = tokio::spawn(async move {
        axum::serve(listener, local_app).await.unwrap();
    });
    let (mut local, _) =
        tokio_tungstenite::connect_async(format!("ws://{address}/ws?token=ui-token"))
            .await
            .unwrap();
    send_json(&mut local, json!({"type":"pull_request_linked_threads","reqId":"local-links","clientRequestId":"local-links","cwd":project_a.path(),"threadId":threads[0].0,"pullRequest":{"host":"github.com","repository":"owner/repo","number":42}})).await;
    let local_reply = read_until(&mut local, |v| v["reqId"] == "local-links").await;
    assert_eq!(
        local_reply["value"]["pullRequestLinkedThreads"]["threads"]
            .as_array()
            .unwrap()
            .len(),
        3,
        "{local_reply}"
    );
    let mut ws = mesh.connect().await;
    send_json(&mut ws, json!({"type":"pull_request_linked_threads","reqId":"links","clientRequestId":"links","cwd":project_a.path(),"threadId":threads[0].0,"machine":remote_machine(),"pullRequest":{"host":"github.com","repository":"owner/repo","number":42}})).await;
    let reply = read_until(&mut ws, |v| v["reqId"] == "links").await;
    assert_eq!(reply["ok"], true, "{reply}");
    let rows = reply["value"]["pullRequestLinkedThreads"]["threads"]
        .as_array()
        .unwrap();
    assert_eq!(rows.len(), 1, "{reply}");
    assert_eq!(rows[0]["id"], threads[0].0.as_str());
    local_server.abort();
    mesh.close().await;
}

#[tokio::test]
async fn remote_publish_repository_reaches_owner() {
    let mesh = Mesh::new(false).await;
    let work = tempfile::tempdir().unwrap();
    let tid = start_thread_in(&mesh.b.host, work.path()).await;
    let mut ws = mesh.connect().await;
    send_json(&mut ws, json!({"type":"publish_repository", "expectedAccount":"owner", "reqId":"remote-publish", "clientRequestId":"remote-publish", "cwd":work.path().to_str().unwrap(), "threadId":tid.as_str(), "machine":remote_machine(), "provider":"gitlab", "repository":"owner/repo", "visibility":"private", "remoteName":"origin", "protocol":"ssh"})).await;
    let reply = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "remote-publish"
    })
    .await;
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("only for GitHub"),
        "{reply}"
    );
    mesh.close().await;
}

#[tokio::test]
async fn remote_git_init_initializes_owner_workspace() {
    let mesh = Mesh::new(false).await;
    let work = tempfile::tempdir().unwrap();
    let tid = start_thread_in(&mesh.b.host, work.path()).await;
    let mut ws = mesh.connect().await;
    send_json(&mut ws, json!({"type":"git_init", "reqId":"remote-init", "clientRequestId":"remote-init", "cwd":work.path().to_str().unwrap(), "threadId":tid.as_str(), "machine":remote_machine()})).await;
    let reply = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "remote-init"
    })
    .await;
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(work.path().join(".git").exists());
    mesh.close().await;
}

#[tokio::test]
async fn panel_stream_refuses_vcs_subscriptions_and_git_run_action_without_control_threads_grant() {
    let mesh = Mesh::new(false).await;
    let remote_repo = tempfile::tempdir().unwrap();
    git(remote_repo.path(), &["init", "-q", "-b", "main"]);
    git(remote_repo.path(), &["config", "user.name", "Test User"]);
    git(
        remote_repo.path(),
        &["config", "user.email", "test@example.com"],
    );
    std::fs::write(remote_repo.path().join("README.md"), "base\n").unwrap();
    git(remote_repo.path(), &["add", "."]);
    git(remote_repo.path(), &["commit", "-q", "-m", "initial"]);
    std::fs::write(remote_repo.path().join("dirty.txt"), "uncommitted\n").unwrap();

    let remote_cwd = remote_repo.path().to_string_lossy().into_owned();
    let remote_tid = start_thread_in(&mesh.b.host, remote_repo.path()).await;

    // Deny only ControlThreads while keeping ManageSettings active so `/mesh/panel_stream`
    // upgrades succeed and every VCS/Git panel arm must enforce `panel_peer_allowed` fail-closed.
    mesh.access
        .deny_capability_for_test("node-a", PeerCapability::ControlThreads);

    let mut ws = mesh.connect().await;

    // 1. subscribe_vcs_status fails closed with not_allowed.
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_vcs_status",
            "subId": "denied-vcs-status",
            "cwd": remote_cwd,
            "threadId": remote_tid.as_str(),
            "includeBranchChanges": true,
            "machine": remote_machine()
        }),
    )
    .await;
    let status_err = read_until(&mut ws, |v| {
        assert!(
            !(v["type"] == "vcs_status_changed" && v["subId"] == "denied-vcs-status"),
            "peer without ControlThreads must never receive vcs_status_changed: {v}"
        );
        v["type"] == "error" && v["subId"] == "denied-vcs-status"
    })
    .await;
    assert_eq!(status_err["code"], "not_allowed", "{status_err}");

    // 2. subscribe_vcs_branch fails closed with not_allowed.
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_vcs_branch",
            "subId": "denied-vcs-branch",
            "cwd": remote_cwd,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let branch_err = read_until(&mut ws, |v| {
        assert!(
            !(v["type"] == "vcs_branch_changed" && v["subId"] == "denied-vcs-branch"),
            "peer without ControlThreads must never receive vcs_branch_changed: {v}"
        );
        v["type"] == "error" && v["subId"] == "denied-vcs-branch"
    })
    .await;
    assert_eq!(branch_err["code"], "not_allowed", "{branch_err}");

    // 3. git_run_action fails closed with not_allowed BEFORE thread/cwd validation or git mutation.
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "reqId": "denied-git-action",
            "clientRequestId": "cid-denied-git-action",
            "cwd": remote_cwd,
            "action": "commit",
            "commitMessage": "must not commit",
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let action_err = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "denied-git-action"
    })
    .await;
    assert_eq!(action_err["ok"], false, "{action_err}");
    assert_eq!(action_err["error"]["reason"], "not_allowed", "{action_err}");

    // 4. git_run_action for an unknown threadId also returns not_allowed (no thread existence leak).
    send_json(
        &mut ws,
        json!({
            "type": "git_run_action",
            "reqId": "denied-git-action-missing-tid",
            "clientRequestId": "cid-denied-git-action-missing-tid",
            "cwd": remote_cwd,
            "action": "commit",
            "commitMessage": "must not leak",
            "threadId": "thr_does_not_exist",
            "machine": remote_machine()
        }),
    )
    .await;
    let missing_err = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "denied-git-action-missing-tid"
    })
    .await;
    assert_eq!(missing_err["ok"], false, "{missing_err}");
    assert_eq!(
        missing_err["error"]["reason"], "not_allowed",
        "{missing_err}"
    );

    // Verify Host B's repository was never mutated (still only 1 commit).
    assert_eq!(
        git(remote_repo.path(), &["rev-list", "--count", "HEAD"]).trim(),
        "1"
    );

    mesh.close().await;
}

#[tokio::test]
async fn revoking_control_threads_tears_down_active_vcs_subscriptions_while_keeping_panel_stream() {
    let mesh = Mesh::new(false).await;
    let remote_repo = tempfile::tempdir().unwrap();
    git(remote_repo.path(), &["init", "-q", "-b", "main"]);
    git(remote_repo.path(), &["config", "user.name", "Test User"]);
    git(
        remote_repo.path(),
        &["config", "user.email", "test@example.com"],
    );
    std::fs::write(remote_repo.path().join("README.md"), "base\n").unwrap();
    git(remote_repo.path(), &["add", "."]);
    git(remote_repo.path(), &["commit", "-q", "-m", "initial"]);

    let remote_cwd = remote_repo.path().to_string_lossy().into_owned();
    let remote_tid = start_thread_in(&mesh.b.host, remote_repo.path()).await;
    let mut ws = mesh.connect().await;

    // 1. Subscribe to both live VCS feeds as an authorized peer and wait for initial snapshots.
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_vcs_status",
            "subId": "revoke-vcs-status",
            "cwd": remote_cwd,
            "threadId": remote_tid.as_str(),
            "includeBranchChanges": false,
            "machine": remote_machine()
        }),
    )
    .await;
    let init_status = read_until(&mut ws, |v| {
        v["type"] == "vcs_status_changed" && v["subId"] == "revoke-vcs-status"
    })
    .await;
    assert_eq!(
        init_status["machine"]["nodeId"], "device-b",
        "{init_status}"
    );

    send_json(
        &mut ws,
        json!({
            "type": "subscribe_vcs_branch",
            "subId": "revoke-vcs-branch",
            "cwd": remote_cwd,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let init_branch = read_until(&mut ws, |v| {
        v["type"] == "vcs_branch_changed" && v["subId"] == "revoke-vcs-branch"
    })
    .await;
    assert_eq!(init_branch["refName"], "main", "{init_branch}");

    // 2. Revoke only ControlThreads (ManageSettings stays granted so `/mesh/panel_stream` remains
    //    open and the per-subscription PeerCapability::ControlThreads sweep must tear down both
    //    active VCS subscriptions with `not_allowed`).
    mesh.access
        .deny_capability_for_test("node-a", PeerCapability::ControlThreads);

    let mut status_revoked = false;
    let mut branch_revoked = false;
    while !(status_revoked && branch_revoked) {
        let frame = read_until(&mut ws, |v| {
            v["type"] == "error"
                && matches!(
                    v["subId"].as_str(),
                    Some("revoke-vcs-status" | "revoke-vcs-branch")
                )
        })
        .await;
        assert_eq!(frame["code"], "not_allowed", "{frame}");
        match frame["subId"].as_str() {
            Some("revoke-vcs-status") => status_revoked = true,
            Some("revoke-vcs-branch") => branch_revoked = true,
            _ => unreachable!(),
        }
    }

    // 3. Mutate files and switch branches on Host B; verify no post-revocation VCS frames arrive
    //    and that re-subscribing fails closed with `not_allowed`.
    std::fs::write(remote_repo.path().join("README.md"), "after-revoke\n").unwrap();
    git(
        remote_repo.path(),
        &["checkout", "-q", "-b", "after-revoke"],
    );

    send_json(
        &mut ws,
        json!({
            "type": "subscribe_vcs_status",
            "subId": "revoke-vcs-status-retry",
            "cwd": remote_cwd,
            "threadId": remote_tid.as_str(),
            "machine": remote_machine()
        }),
    )
    .await;
    let retry_err = read_until(&mut ws, |v| {
        assert!(
            !(matches!(
                v["type"].as_str(),
                Some("vcs_status_changed" | "vcs_branch_changed")
            ) && matches!(
                v["subId"].as_str(),
                Some("revoke-vcs-status" | "revoke-vcs-branch")
            )),
            "revoked VCS subscriptions must never deliver post-revocation updates: {v}"
        );
        v["type"] == "error" && v["subId"] == "revoke-vcs-status-retry"
    })
    .await;
    assert_eq!(retry_err["code"], "not_allowed", "{retry_err}");

    mesh.close().await;
}

#[tokio::test]
async fn remote_pr_write_refuses_another_threads_workspace() {
    let mesh = Mesh::new(false).await;
    let work = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let tid = start_thread_in(&mesh.b.host, work.path()).await;
    let mut ws = mesh.connect().await;
    send_json(&mut ws, json!({"type":"pull_request_comment","reqId":"remote-pr", "clientRequestId":"remote-pr", "cwd":outside.path().to_str().unwrap(), "threadId":tid.as_str(), "machine":remote_machine(), "pullRequest":{"host":"github.com","repository":"owner/repo","number":1}, "input":{"body":"hello"}})).await;
    let reply = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "remote-pr"
    })
    .await;
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["error"]["reason"], "not_allowed", "{reply}");
    mesh.close().await;
}

#[derive(Clone, Copy)]
enum BrokenPanelReply {
    Lost,
    Malformed,
    MissingError,
    MalformedInner,
    Contradictory,
}
struct BrokenPanelDialer(BrokenPanelReply);
#[async_trait]
impl PeerDialer for BrokenPanelDialer {
    async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (client, server) = tokio::io::duplex(1 << 16);
        let mode = self.0;
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: vec![
                        "cards".into(),
                        "remote_dispatch/1".into(),
                        "ui_remote_panels/1".into(),
                    ],
                    host_version: "test".into(),
                },
                machine: MachineRef {
                    node_id: "device-b".into(),
                    name: "Mac B".into(),
                },
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();
            let Some(Ok(Message::Text(request))) = ws.next().await else {
                return;
            };
            let request: Value = serde_json::from_str(&request).unwrap();
            match mode {
                BrokenPanelReply::Lost => {}
                BrokenPanelReply::Malformed => {
                    let response = PeerRpcResponse::ok(
                        request["reqId"].as_str().unwrap().into(),
                        json!({"unexpected":true}),
                    );
                    ws.send(Message::Text(
                        serde_json::to_string(&response).unwrap().into(),
                    ))
                    .await
                    .unwrap();
                }
                BrokenPanelReply::MalformedInner => {
                    let response = PeerRpcResponse::ok(
                        request["reqId"].as_str().unwrap().into(),
                        json!({"Ok":"invalid"}),
                    );
                    ws.send(Message::Text(
                        serde_json::to_string(&response).unwrap().into(),
                    ))
                    .await
                    .unwrap();
                }
                BrokenPanelReply::Contradictory => {
                    let response = json!({"reqId":request["reqId"],"ok":true,"value":{"Ok":{}},"error":{"code":"internal","reason":"internal","message":"bad","retryable":false}});
                    ws.send(Message::Text(response.to_string().into()))
                        .await
                        .unwrap();
                }
                BrokenPanelReply::MissingError => {
                    let response = json!({"reqId":request["reqId"],"ok":false});
                    ws.send(Message::Text(response.to_string().into()))
                        .await
                        .unwrap();
                }
            }
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: "node-b".into(),
            peer_name: "Mac B".into(),
            expect_device: Some("device-b".into()),
        })
    }
}

#[tokio::test]
async fn ambiguous_remote_pr_write_replies_are_nonretryable_unknown() {
    let a = open_test_host("device-a", "Mac A", false).await;
    let machine: MachineRef = serde_json::from_value(remote_machine()).unwrap();
    for mode in [
        BrokenPanelReply::Lost,
        BrokenPanelReply::Malformed,
        BrokenPanelReply::MissingError,
        BrokenPanelReply::MalformedInner,
        BrokenPanelReply::Contradictory,
    ] {
        a.host.set_peer_dialer(Arc::new(BrokenPanelDialer(mode)));
        let frame:ClientFrame=serde_json::from_value(json!({"type":"pull_request_comment","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","machine":remote_machine(),"pullRequest":{"host":"github.com","repository":"owner/repo","number":1},"input":{"body":"hello"}})).unwrap();
        let err = a.host.remote_panel_rpc(&machine, frame).await.unwrap_err();
        assert_eq!(err.reason, "unknown_outcome", "{err:?}");
        assert!(!err.retryable, "{err:?}");
        assert!(err.message.contains("pull request"), "{err:?}");
    }
    a.host.shutdown().await;
}

#[tokio::test]
async fn lost_remote_read_remains_retryable() {
    let a = open_test_host("device-a", "Mac A", false).await;
    a.host
        .set_peer_dialer(Arc::new(BrokenPanelDialer(BrokenPanelReply::Lost)));
    let machine: MachineRef = serde_json::from_value(remote_machine()).unwrap();
    let frame:ClientFrame=serde_json::from_value(json!({"type":"pull_request_capabilities","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","machine":remote_machine(),"pullRequest":{"host":"github.com","repository":"owner/repo","number":1}})).unwrap();
    let err = a.host.remote_panel_rpc(&machine, frame).await.unwrap_err();
    assert_eq!(err.reason, "remote_unreachable");
    assert!(err.retryable);
    a.host.shutdown().await;
}

#[tokio::test]
async fn lost_remote_nonforge_mutation_keeps_existing_retry_policy() {
    let a = open_test_host("device-a", "Mac A", false).await;
    a.host
        .set_peer_dialer(Arc::new(BrokenPanelDialer(BrokenPanelReply::Lost)));
    let machine: MachineRef = serde_json::from_value(remote_machine()).unwrap();
    let frame: ClientFrame = serde_json::from_value(json!({"type":"git_init","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","machine":remote_machine()})).unwrap();
    let err = a.host.remote_panel_rpc(&machine, frame).await.unwrap_err();
    assert_eq!(err.reason, "unknown_outcome");
    assert!(err.retryable);
    a.host.shutdown().await;
}

#[tokio::test]
async fn lost_remote_git_action_and_publish_are_nonretryable_unknown() {
    let a = open_test_host("device-a", "Mac A", false).await;
    a.host
        .set_peer_dialer(Arc::new(BrokenPanelDialer(BrokenPanelReply::Lost)));
    let machine: MachineRef = serde_json::from_value(remote_machine()).unwrap();
    for value in [
        json!({"type":"git_run_action","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","machine":remote_machine(),"action":"commit"}),
        json!({"type":"git_pull","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","machine":remote_machine()}),
        json!({"type":"git_prepare_pull_request_thread","reqId":"r","clientRequestId":"c","cwd":"/repo","reference":"7","mode":"local","threadId":"t","machine":remote_machine()}),
        json!({"type":"publish_repository","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","machine":remote_machine(),"provider":"github","repository":"owner/repo","expectedAccount":"owner","visibility":"private","remoteName":"origin","protocol":"ssh"}),
    ] {
        let frame: ClientFrame = serde_json::from_value(value).unwrap();
        let err = a.host.remote_panel_rpc(&machine, frame).await.unwrap_err();
        assert_eq!(err.reason, "unknown_outcome", "{err:?}");
        assert!(!err.retryable, "{err:?}");
        assert!(err.message.contains("repository"), "{err:?}");
    }
    a.host.shutdown().await;
}

#[tokio::test]
async fn remote_watch_thread_pull_request_forwards_to_owner() {
    use goat2_contracts::{PullRequestChecksState, PullRequestState, PullRequestSummary};
    use goat2_host::forge::host::{ForgeHostConfig, ForgePollCadence};
    use goat2_host::forge::protocol::{
        PullRequestActivity as ProtoActivity, PullRequestCheck as ProtoCheck,
        PullRequestDetail as ProtoDetail,
    };
    use goat2_host::forge::{ForgeBackend, ForgeBackendError, ForgeService, PullRequestRef};
    use std::num::NonZeroU32;

    struct RemoteWatchBackend(ProtoDetail);

    #[async_trait]
    impl ForgeBackend for RemoteWatchBackend {
        async fn read_pull_request(
            &self,
            _request: &PullRequestRef,
        ) -> Result<PullRequestSummary, ForgeBackendError> {
            Ok(self.0.summary.clone())
        }
        async fn read_detail(
            &self,
            _request: &PullRequestRef,
        ) -> Result<ProtoDetail, ForgeBackendError> {
            Ok(self.0.clone())
        }
        async fn read_activity(
            &self,
            _request: &PullRequestRef,
        ) -> Result<ProtoActivity, ForgeBackendError> {
            Ok(ProtoActivity {
                comments: Vec::new(),
                comments_truncated: false,
                review_threads_truncated: false,
                viewer: "bot-viewer".into(),
                check_runs: Vec::new(),
            })
        }
    }

    let detail = ProtoDetail {
        merge_queue: None,
        merge_queue_removal: None,
        closing_issues: None,
        maintainer_can_modify: None,
        can_edit_maintainer_edits: None,
        summary: PullRequestSummary {
            host: "github.com".into(),
            repository: "owner/repo".into(),
            number: NonZeroU32::new(42).unwrap(),
            url: "https://github.com/owner/repo/pull/42".into(),
            state: PullRequestState::Open,
            title: "Remote watched PR".into(),
            head_branch: "feat/remote-watch".into(),
            base_branch: "main".into(),
            is_draft: false,
            updated_at: Some("2026-12-04T09:00:00Z".into()),
            synced_at: "2026-12-04T09:00:00Z".into(),
            author: None,
            additions: Some(4),
            deletions: Some(1),
            changed_files: Some(1),
            review_decision: None,
            checks_state: Some(PullRequestChecksState::Pending),
            mergeability: None,
            rebase_required: None,
            labels: None,
            viewer_review_requested: None,
            merged_at: None,
            closed_at: None,
            watching: None,
        },
        merge_state_status: None,
        behind_by: None,
        body: Some("Body".into()),
        head_sha: Some("deadbeef".into()),
        reviewers: None,
        checks: Some(vec![ProtoCheck {
            name: "ci/rust".into(),
            status: "pending".into(),
            description: Some("running".into()),
            url: Some("https://github.com/owner/repo/runs/1".into()),
            required: Some(true),
            placeholder: None,
        }]),
        merge_capabilities: None,
    };
    let forge_b = ForgeHostConfig {
        service: Some(ForgeService::new(Arc::new(RemoteWatchBackend(detail)))),
        pr_driver: None,
        text_generator: None,
        credential_source: None,
        gitea_credentials: None,
        cli_credentials: None,
        github_app: None,
        gh_program: None,
        azure_credentials: None,
        poll: ForgePollCadence {
            open_interval: Duration::from_secs(600),
            checks_pending_interval: Duration::from_secs(600),
            merged_interval: Duration::from_secs(600),
        },
        git: Default::default(),
    };
    let mesh = Mesh::new_with_forge_b(false, Some(forge_b)).await;
    let work = tempfile::tempdir().unwrap();
    let tid = start_thread_in(&mesh.b.host, work.path()).await;
    let mut ws = mesh.connect().await;

    // Host A sends watch_thread_pull_request(watching=true) targeting Host B; it must pass
    // PeerRpcBody::UiThreadPanel (ALLOWED_PANEL_TYPES) and register the watch on Host B.
    send_json(
        &mut ws,
        json!({
            "type": "watch_thread_pull_request",
            "reqId": "remote-watch-on",
            "clientRequestId": "remote-watch-on",
            "threadId": tid.as_str(),
            "pullRequest": {
                "host": "github.com",
                "repository": "owner/repo",
                "number": 42
            },
            "watching": true,
            "url": "https://github.com/owner/repo/pull/42",
            "machine": remote_machine()
        }),
    )
    .await;
    let watch_on = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "remote-watch-on"
    })
    .await;
    assert_eq!(watch_on["ok"], true, "{watch_on}");

    let card_watching = mesh
        .b
        .host
        .serve_card(mesh.b.host.store().card(&tid).expect("owner card exists"));
    let prs_on = card_watching
        .pull_requests
        .as_deref()
        .expect("owner card projects watched PR");
    assert_eq!(prs_on.len(), 1);
    assert_eq!(prs_on[0].number.get(), 42);
    assert!(prs_on[0].watching);
    assert!(prs_on[0].watch_holding);

    // Stopping the watch remotely must also forward cleanly and clear watching on Host B.
    send_json(
        &mut ws,
        json!({
            "type": "watch_thread_pull_request",
            "reqId": "remote-watch-off",
            "clientRequestId": "remote-watch-off",
            "threadId": tid.as_str(),
            "pullRequest": {
                "host": "github.com",
                "repository": "owner/repo",
                "number": 42
            },
            "watching": false,
            "machine": remote_machine()
        }),
    )
    .await;
    let watch_off = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "remote-watch-off"
    })
    .await;
    assert_eq!(watch_off["ok"], true, "{watch_off}");

    let card_unwatched = mesh
        .b
        .host
        .serve_card(mesh.b.host.store().card(&tid).expect("owner card exists"));
    let prs_off = card_unwatched
        .pull_requests
        .as_deref()
        .expect("owner card retains linked PR");
    assert_eq!(prs_off.len(), 1);
    assert!(!prs_off[0].watching);
    assert!(!prs_off[0].watch_holding);

    mesh.close().await;
}

// L6 (docs/design/forge-remote-pr-worktree.md): a person on A checks out a fork PR into a worktree on B,
// the machine that owns the thread, and starts the PR thread there.
struct PrWorktreeBackend {
    summary: goat2_contracts::PullRequestSummary,
    head_sha: String,
    checkout_calls: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl goat2_host::forge::ForgeBackend for PrWorktreeBackend {
    async fn read_pr(
        &self,
        request: &goat2_host::forge::PullRequestRef,
        params: &goat2_host::forge::PrReadParams,
    ) -> Result<goat2_host::forge::ForgeRead, goat2_host::forge::ForgeBackendError> {
        match params {
            goat2_host::forge::PrReadParams::CheckoutInfo => {
                self.checkout_calls
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(goat2_host::forge::ForgeRead::CheckoutInfo(
                    goat2_host::forge::checkout_info::CheckoutInfo {
                        number: request.number,
                        title: self.summary.title.clone(),
                        url: self.summary.url.clone(),
                        base_branch: "main".into(),
                        head_branch: "fix".into(),
                        head_sha: Some(self.head_sha.clone()),
                        head_repository_name_with_owner: Some("fork/repo".into()),
                        is_cross_repository: true,
                        head_ref: format!("refs/pull/{}/head", request.number),
                        head_repository_clone_url: None,
                    },
                ))
            }
            _ => Err(Box::new(goat2_host::forge::ForgeError::NotFound)),
        }
    }
    async fn read_pull_request(
        &self,
        _request: &goat2_host::forge::PullRequestRef,
    ) -> Result<goat2_contracts::PullRequestSummary, goat2_host::forge::ForgeBackendError> {
        Ok(self.summary.clone())
    }
    async fn read_detail(
        &self,
        _request: &goat2_host::forge::PullRequestRef,
    ) -> Result<goat2_host::forge::protocol::PullRequestDetail, goat2_host::forge::ForgeBackendError>
    {
        Ok(goat2_host::forge::protocol::PullRequestDetail {
            maintainer_can_modify: None,
            can_edit_maintainer_edits: None,
            merge_queue: None,
            merge_queue_removal: None,
            closing_issues: None,
            merge_state_status: None,
            behind_by: None,
            summary: self.summary.clone(),
            body: None,
            head_sha: Some(self.head_sha.clone()),
            reviewers: None,
            checks: None,
            merge_capabilities: None,
        })
    }
}

/// B's repository: origin and the fork are local bare repositories behind GitHub URLs (insteadOf), PR #7's
/// head is a fork commit, a local branch named like the PR head points elsewhere, and the main checkout
/// has an uncommitted change. Returns (root guard, work, base head, PR head).
fn pr_worktree_repo() -> (tempfile::TempDir, std::path::PathBuf, String, String) {
    let root = tempfile::tempdir().unwrap();
    let origin = root.path().join("origin.git");
    let fork = root.path().join("fork.git");
    let work = root.path().join("work");
    for dir in [&origin, &fork, &work] {
        std::fs::create_dir_all(dir).unwrap();
    }
    git(&origin, &["init", "-q", "--bare", "--initial-branch=main"]);
    git(&fork, &["init", "-q", "--bare", "--initial-branch=main"]);
    git(&work, &["init", "-q", "--initial-branch=main"]);
    std::fs::write(work.join("README.md"), "base\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "base"]);
    let base = git(&work, &["rev-parse", "HEAD"]);
    git(
        &work,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/owner/repo.git",
        ],
    );
    for (bare, url) in [
        (&origin, "https://github.com/owner/repo.git"),
        (&fork, "https://github.com/fork/repo.git"),
    ] {
        git(
            &work,
            &[
                "config",
                &format!("url.file://{}.insteadOf", bare.display()),
                url,
            ],
        );
    }
    git(&work, &["push", "-q", "origin", "main"]);
    git(&work, &["checkout", "-q", "-b", "contributor"]);
    std::fs::write(work.join("README.md"), "fork change\n").unwrap();
    git(&work, &["commit", "-q", "-am", "fork change"]);
    let head = git(&work, &["rev-parse", "HEAD"]);
    git(&work, &["push", "-q", "origin", "HEAD:refs/pull/7/head"]);
    git(
        &work,
        &[
            "push",
            "-q",
            "https://github.com/fork/repo.git",
            "HEAD:refs/heads/fix",
        ],
    );
    git(&work, &["checkout", "-q", "main"]);
    git(&work, &["branch", "-q", "-D", "contributor"]);
    git(&work, &["branch", "-q", "fix"]);
    std::fs::write(work.join("README.md"), "uncommitted on b\n").unwrap();
    (root, work, base, head)
}

fn pr_worktree_forge(
    head: &str,
) -> (
    goat2_host::forge::host::ForgeHostConfig,
    Arc<PrWorktreeBackend>,
) {
    use goat2_contracts::{PullRequestState, PullRequestSummary};
    use goat2_host::forge::ForgeService;
    use goat2_host::forge::host::{ForgeHostConfig, ForgePollCadence};
    let backend = Arc::new(PrWorktreeBackend {
        summary: PullRequestSummary {
            host: "github.com".into(),
            repository: "owner/repo".into(),
            number: std::num::NonZeroU32::new(7).unwrap(),
            url: "https://github.com/owner/repo/pull/7".into(),
            state: PullRequestState::Open,
            title: "Fork fix".into(),
            head_branch: "fix".into(),
            base_branch: "main".into(),
            is_draft: false,
            updated_at: Some("2026-12-07T09:00:00Z".into()),
            synced_at: "2026-12-07T09:00:00Z".into(),
            author: None,
            additions: None,
            deletions: None,
            changed_files: None,
            review_decision: None,
            checks_state: None,
            mergeability: None,
            rebase_required: None,
            labels: None,
            viewer_review_requested: None,
            merged_at: None,
            closed_at: None,
            watching: None,
        },
        head_sha: head.to_owned(),
        checkout_calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let config = ForgeHostConfig {
        azure_credentials: None,
        gitea_credentials: None,
        github_app: None,
        gh_program: None,
        service: Some(ForgeService::new(backend.clone())),
        pr_driver: None,
        text_generator: None,
        credential_source: None,
        cli_credentials: None,
        poll: ForgePollCadence {
            open_interval: Duration::from_secs(600),
            checks_pending_interval: Duration::from_secs(600),
            merged_interval: Duration::from_secs(600),
        },
        git: Default::default(),
    };
    (config, backend)
}

#[tokio::test]
async fn remote_pr_worktree_checkout_runs_on_owner_and_starts_thread_there() {
    let (_repo, work, base, head) = pr_worktree_repo();
    let (forge_b, backend) = pr_worktree_forge(&head);
    let mesh = Mesh::new_with_forge_b(false, Some(forge_b)).await;
    let tid = start_thread_in(&mesh.b.host, &work).await;
    let cwd = work.to_str().unwrap();
    let fix_before = git(&work, &["rev-parse", "fix"]);
    let mut ws = mesh.connect().await;

    // The UI learns from A that B prepares PR worktrees (B advertises ui_remote_panels.pr_worktree/1).
    send_json(&mut ws, json!({"type":"get_machine_new_thread_options", "reqId":"options", "clientRequestId":"options", "machine":remote_machine()})).await;
    let options = read_until(&mut ws, |v| v["reqId"] == "options").await;
    assert_eq!(options["ok"], true, "{options}");
    assert_eq!(
        options["value"]["machineNewThreadOptions"]["prWorktreeCheckout"], true,
        "{options}"
    );

    let prepare = json!({"type":"git_prepare_pull_request_thread", "reqId":"prepare", "clientRequestId":"pr-worktree-key", "cwd":cwd, "threadId":tid.as_str(), "reference":{"host":"github.com","repository":"owner/repo","number":7}, "mode":"worktree", "machine":remote_machine()});
    send_json(&mut ws, prepare.clone()).await;
    let prepared = read_until(&mut ws, |v| v["reqId"] == "prepare").await;
    assert_eq!(prepared["ok"], true, "{prepared}");
    let result = &prepared["value"]["gitPreparePullRequestThread"];
    assert_eq!(result["isOnPullRequestHead"], true, "{prepared}");
    let branch = result["branch"].as_str().unwrap().to_owned();
    let path = std::path::PathBuf::from(result["worktreePath"].as_str().unwrap());

    // The worktree is B's: in B's managed worktrees folder, on the fork PR's head, under a branch that
    // leaves B's same-named local branch alone. B's main checkout keeps its branch, HEAD and edit.
    let managed = std::fs::canonicalize(mesh.b._dir.path())
        .unwrap()
        .join("worktrees");
    assert!(
        std::fs::canonicalize(&path).unwrap().starts_with(&managed),
        "{} not under {}",
        path.display(),
        managed.display()
    );
    assert_eq!(git(&path, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&path, &["branch", "--show-current"]), branch);
    assert_ne!(branch, "fix");
    assert_eq!(git(&work, &["rev-parse", "fix"]), fix_before);
    assert_eq!(git(&work, &["branch", "--show-current"]), "main");
    assert_eq!(git(&work, &["rev-parse", "HEAD"]), base);
    assert_eq!(
        std::fs::read_to_string(work.join("README.md")).unwrap(),
        "uncommitted on b\n"
    );

    // The same key from A replays B's receipt; nothing is fetched or checked out again.
    let mut again = prepare.clone();
    again["reqId"] = "prepare-again".into();
    send_json(&mut ws, again).await;
    let replayed = read_until(&mut ws, |v| v["reqId"] == "prepare-again").await;
    assert_eq!(
        replayed["value"]["gitPreparePullRequestThread"], *result,
        "{replayed}"
    );
    assert_eq!(
        backend
            .checkout_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        1
    );

    // B's own UI using the same clientRequestId with other arguments is a different request on B: it runs
    // (and meets B's dirty checkout) instead of replaying or conflicting with A's receipt.
    let local: ClientFrame = serde_json::from_value(json!({"type":"git_prepare_pull_request_thread", "reqId":"b-local", "clientRequestId":"pr-worktree-key", "cwd":cwd, "threadId":tid.as_str(), "reference":{"host":"github.com","repository":"owner/repo","number":7}, "mode":"local"})).unwrap();
    let error = mesh.b.host.command(local).await.unwrap_err();
    assert_eq!(error.reason, "failed_precondition", "{error:?}");
    assert!(error.message.contains("uncommitted changes"), "{error:?}");
    assert_eq!(
        backend
            .checkout_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        2
    );

    // A starts the PR thread on B in that worktree, as the PR panel does after a prepare.
    send_json(&mut ws, json!({"type":"start_thread", "reqId":"start-pr", "clientRequestId":"start-pr", "kind":"user", "title":"PR #7: Fork fix", "modelSelection":{"instanceId":"codex","model":"m"}, "runtimeMode":"full-access", "cwd":cwd, "machine":remote_machine(), "workspaceStrategy":{"type":"existing_worktree","worktreePath":path.to_str().unwrap(),"branch":branch}})).await;
    let started = read_until(&mut ws, |v| v["reqId"] == "start-pr").await;
    assert_eq!(started["ok"], true, "{started}");
    let new_id: ThreadId = serde_json::from_value(started["value"]["threadId"].clone()).unwrap();
    // The worktree is attached (checked against B's repository and managed roots) with the first message.
    send_json(&mut ws, json!({"type":"send_input", "reqId":"first", "clientRequestId":"first-pr-message", "threadId":new_id.as_str(), "machine":remote_machine(), "text":"review this PR", "mode":"followup"})).await;
    let first = read_until(&mut ws, |v| v["reqId"] == "first").await;
    assert_eq!(first["ok"], true, "{first}");
    let workspace = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(ws) = mesh
                .b
                .host
                .store()
                .card(&new_id)
                .and_then(|card| card.workspace)
                && ws.preparation == Some(WorktreePreparation::Ready)
            {
                return ws;
            }
            // discipline-allow: test-fixed-sleep poll interval of a loop bounded by the 10 s timeout above; no read-back after a fixed sleep
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "the PR thread's workspace on B never became ready: {:?}",
            mesh.b.host.store().card(&new_id).map(|card| card.workspace)
        )
    });
    assert_eq!(workspace.mode, ThreadEnvMode::Worktree);
    assert_eq!(
        std::fs::canonicalize(workspace.worktree_path.as_deref().unwrap()).unwrap(),
        std::fs::canonicalize(&path).unwrap()
    );
    assert_eq!(workspace.branch.as_deref(), Some(branch.as_str()));
    assert!(workspace.managed, "{workspace:?}");
    assert!(mesh.a.host.store().card(&new_id).is_none());
    mesh.close().await;
}

/// An owner that does not advertise ui_remote_panels.pr_worktree/1: A never sends it a worktree checkout,
/// and A's answer to the UI says the option is off even when the owner's reply claims otherwise.
struct OlderOwnerDialer {
    panel_requests: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait]
impl PeerDialer for OlderOwnerDialer {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        (device_id == "device-b").then(|| "node-b".to_owned())
    }

    async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (client, server) = tokio::io::duplex(1 << 16);
        let panel_requests = self.panel_requests.clone();
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: vec![
                        "cards".into(),
                        "remote_dispatch/1".into(),
                        "ui_new_thread_options/1".into(),
                        "ui_remote_panels/1".into(),
                    ],
                    host_version: "older".into(),
                },
                machine: MachineRef {
                    node_id: "device-b".into(),
                    name: "Mac B".into(),
                },
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();
            while let Some(Ok(Message::Text(request))) = ws.next().await {
                let request: Value = serde_json::from_str(&request).unwrap();
                if request["body"]["op"] != "ui_new_thread_options" {
                    panel_requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    continue;
                }
                let response = PeerRpcResponse::ok(
                    request["reqId"].as_str().unwrap().into(),
                    json!({"projects":[], "providers":[], "worktreeProjectIds":[], "prWorktreeCheckout":true}),
                );
                ws.send(Message::Text(
                    serde_json::to_string(&response).unwrap().into(),
                ))
                .await
                .unwrap();
            }
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: "node-b".into(),
            peer_name: "Mac B".into(),
            expect_device: Some("device-b".into()),
        })
    }
}

#[tokio::test]
async fn older_owner_never_receives_a_pr_worktree_checkout() {
    let a = open_test_host("device-a", "Mac A", false).await;
    let panel_requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    a.host.set_peer_dialer(Arc::new(OlderOwnerDialer {
        panel_requests: panel_requests.clone(),
    }));
    let machine: MachineRef = serde_json::from_value(remote_machine()).unwrap();
    let frame: ClientFrame = serde_json::from_value(json!({"type":"git_prepare_pull_request_thread","reqId":"r","clientRequestId":"c","cwd":"/repo","reference":"7","mode":"worktree","threadId":"t","machine":remote_machine()})).unwrap();
    let err = a.host.remote_panel_rpc(&machine, frame).await.unwrap_err();
    assert_eq!(err.reason, "remote_outdated", "{err:?}");
    assert!(err.message.contains("worktree"), "{err:?}");
    assert_eq!(panel_requests.load(std::sync::atomic::Ordering::SeqCst), 0);

    let options: ClientFrame = serde_json::from_value(json!({"type":"get_machine_new_thread_options","reqId":"o","clientRequestId":"o","machine":remote_machine()})).unwrap();
    let value = a.host.command(options).await.unwrap();
    let options = value.machine_new_thread_options.expect("options");
    assert!(
        !options.pr_worktree_checkout,
        "a claim in the owner's reply is not trusted"
    );
    a.host.shutdown().await;
}

#[tokio::test]
async fn older_owner_never_receives_deployment_reads_or_reviews() {
    let a = open_test_host("device-a", "Mac A", false).await;
    let panel_requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    a.host.set_peer_dialer(Arc::new(OlderOwnerDialer {
        panel_requests: panel_requests.clone(),
    }));
    let machine: MachineRef = serde_json::from_value(remote_machine()).unwrap();
    for (kind, input) in [
        ("pull_request_deployments", None),
        (
            "pull_request_run_action",
            Some(
                json!({"action":"approve-deployment","headSha":"a".repeat(40),"runId":7,"environmentIds":[4]}),
            ),
        ),
        (
            "pull_request_run_action",
            Some(
                json!({"action":"reject-deployment","headSha":"a".repeat(40),"runId":7,"environmentIds":[4]}),
            ),
        ),
    ] {
        let mut raw = json!({"type":kind,"reqId":"r","clientRequestId":"c","cwd":"/repo","pullRequest":{"host":"github.com","repository":"owner/repo","number":1},"threadId":"t","machine":remote_machine()});
        if let Some(input) = input {
            raw["input"] = input;
        }
        let frame: ClientFrame = serde_json::from_value(raw).unwrap();
        let err = a.host.remote_panel_rpc(&machine, frame).await.unwrap_err();
        assert_eq!(err.reason, "remote_outdated", "{err:?}");
        assert_eq!(panel_requests.load(std::sync::atomic::Ordering::SeqCst), 0);
    }
    a.host.shutdown().await;
}

#[tokio::test]
async fn older_owner_never_receives_issue_writes() {
    let a = open_test_host("device-a", "Mac A", false).await;
    let panel_requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    a.host.set_peer_dialer(Arc::new(OlderOwnerDialer {
        panel_requests: panel_requests.clone(),
    }));
    let machine: MachineRef = serde_json::from_value(remote_machine()).unwrap();
    let frame: ClientFrame = serde_json::from_value(json!({"type":"issue_write","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","machine":remote_machine(),"issue":{"host":"github.com","repository":"a/b","number":7},"expectedAccountId":"viewer-1","input":{"kind":"comment","body":"hello"}})).unwrap();
    let err = a.host.remote_panel_rpc(&machine, frame).await.unwrap_err();
    assert_eq!(err.reason, "remote_outdated", "{err:?}");
    assert_eq!(panel_requests.load(std::sync::atomic::Ordering::SeqCst), 0);
    a.host.shutdown().await;
}

/// The Files tree's New folder on a thread of another machine: made in the owner's workspace (never here),
/// a repeat of the same key replays the owner's first answer, a taken or bad name is refused there.
#[tokio::test]
async fn remote_new_folder_is_made_once_in_the_owner_workspace() {
    let mesh = Mesh::new(false).await;
    let remote_ws = tempfile::tempdir().unwrap();
    let remote_tid = start_thread_in(&mesh.b.host, remote_ws.path()).await;
    let remote_cwd = remote_ws.path().to_str().unwrap();
    let mut ws = mesh.connect().await;
    let mut ask = async |req: &str, key: &str, path: &str| {
        send_json(
            &mut ws,
            json!({
                "type": "workspace_create_directory",
                "reqId": req,
                "clientRequestId": key,
                "cwd": remote_cwd,
                "relativePath": path,
                "threadId": remote_tid.as_str(),
                "machine": remote_machine()
            }),
        )
        .await;
        read_until(&mut ws, |v| {
            v["type"] == "command_result" && v["reqId"] == req
        })
        .await
    };
    let made = ask("r1", "k1", "src/new").await;
    assert_eq!(made["ok"], true, "{made}");
    assert_eq!(
        made["value"]["workspaceDirectoryCreated"]["relativePath"],
        "src/new"
    );
    assert!(remote_ws.path().join("src/new").is_dir());
    let again = ask("r2", "k1", "src/new").await;
    assert_eq!(
        again["ok"], true,
        "the owner replays its first answer: {again}"
    );
    let taken = ask("r3", "k3", "src/new").await;
    assert_eq!(taken["ok"], false, "{taken}");
    assert_eq!(taken["error"]["reason"], "already_exists", "{taken}");
    let escape = ask("r4", "k4", "../out").await;
    assert_eq!(escape["error"]["reason"], "invalid_name", "{escape}");
    mesh.close().await;
}
