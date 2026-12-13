//! Two-host integration tests for provider steps run on another machine (install, sign-in,
//! sign-out, ACP registry) over authenticated Pen 2 peer RPC (`/mesh/rpc`,
//! `PeerRpcBody::UiProviderFlow`, `ui_remote_panels.provider_flows/1`).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;
use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, HostFrame, HostSettings, MachineRef, MeshHello, TurnItem};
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
    MESH_CAP_REMOTE_DISPATCH, Peer, PeerAccess, PeerIo, peer_io, peer_router, serve_peers,
};
use goat2_host::ws::phone::{PhoneFramePolicy, phone_frame_policy};
use goat2_host::ws::{WsOptions, router};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, watch};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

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
    fake: FakeEngine,
    _dir: tempfile::TempDir,
}

async fn open_test_host(device: &str, name: &str) -> TestHost {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
        .with_ws_remote(std::sync::Arc::new(goat2_host_ws::WsRemoteDispatch));
    opts.memory_sample = Duration::from_secs(3600);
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

struct Mesh {
    a: TestHost,
    b: TestHost,
    access: Arc<PeerAccess>,
    peer_server: tokio::task::JoinHandle<()>,
    ui_server: tokio::task::JoinHandle<()>,
    url: String,
}

impl Mesh {
    async fn new() -> Self {
        let a = open_test_host("device-a", "Mac A").await;
        let b = open_test_host("device-b", "Mac B").await;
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

const SECRET: &str = "sk-remote-flow-SECRET-9c1e4b";

fn device_code_start(instance: &str) -> goat2_contracts::ProviderAuthState {
    serde_json::from_value(json!({
        "instanceId": instance, "phase": "waiting", "flowId": "flow-1",
        "authorizationUrl": "https://auth.example.invalid/device",
        "expiresAt": null, "message": null,
        "interaction": {
            "type": "deviceCode", "id": "device-1",
            "url": "https://auth.example.invalid/device", "userCode": "WXYZ-1234"
        }
    }))
    .unwrap()
}

fn sign_in_methods() -> Vec<goat2_contracts::ProviderAuthMethod> {
    vec![
        serde_json::from_value(json!({
            "id": "device", "name": "Sign in with a code", "description": null, "type": "agent"
        }))
        .unwrap(),
    ]
}

fn install_state(phase: &str) -> goat2_contracts::ProviderInstallState {
    serde_json::from_value(json!({
        "driver": "codex", "operationId": "op-1", "phase": phase, "downloadedBytes": 0,
        "totalBytes": null, "version": "0.169.0", "installedVersion": null, "canRemove": false,
        "message": null
    }))
    .unwrap()
}

fn probe(installed: bool) -> goat2_contracts::ProviderProbeResult {
    serde_json::from_value(json!({
        "installed": installed,
        "version": if installed { json!("0.169.0") } else { Value::Null },
        "status": if installed { "ready" } else { "error" },
        "auth": { "status": if installed { "unauthenticated" } else { "unknown" } },
        "models": [],
        "checkedAt": "2026-12-07T00:00:00Z"
    }))
    .unwrap()
}

async fn refresh_local(host: &Host, key: &str) {
    host.command(ClientFrame::RefreshProviders {
        cwd: None,
        req_id: "r".into(),
        client_request_id: key.into(),
        instance_id: None,
        refresh_models: None,
        machine: None,
    })
    .await
    .unwrap();
}

async fn subscribe_remote_providers(ws: &mut UiSocket, sub: &str) {
    send_json(
        ws,
        json!({"type": "subscribe_providers", "subId": sub, "machine": remote_machine()}),
    )
    .await;
    read_until(ws, |v| v["type"] == "providers" && v["subId"] == sub).await;
}

fn files_containing(dir: &std::path::Path, needle: &str, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files_containing(&path, needle, out);
        } else if std::fs::read(&path)
            .is_ok_and(|bytes| bytes.windows(needle.len()).any(|w| w == needle.as_bytes()))
        {
            out.push(path);
        }
    }
}

/// A sign-in started in Mac A's window runs on Mac B: B's driver starts the flow, A's never does;
/// the device code and link come back for the person; the typed API key reaches only B's driver and
/// is never echoed to A or written on A; sign-out runs on B. The request key is scoped to the
/// sending machine, so B's own window with the same key is not answered from A's dedupe.
#[tokio::test]
async fn remote_sign_in_runs_on_the_owner_and_the_credential_lands_only_there() {
    let mesh = Mesh::new().await;
    for t in [&mesh.a, &mesh.b] {
        t.fake
            .set_provider_setup(Some((sign_in_methods(), device_code_start("codex"))), None);
        t.fake.set_probe(Ok(probe(true)));
    }
    refresh_local(&mesh.b.host, "b-refresh").await;
    let mut ws = mesh.connect().await;
    subscribe_remote_providers(&mut ws, "prov-b").await;

    send_json(
        &mut ws,
        json!({
            "type": "provider_auth_start", "reqId": "start-1", "clientRequestId": "k-start",
            "instanceId": "codex", "methodId": "device", "machine": remote_machine()
        }),
    )
    .await;
    let started = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "start-1"
    })
    .await;
    assert_eq!(started["ok"], true, "{started}");
    let state = &started["value"]["authState"];
    assert_eq!(state["phase"], "waiting", "{started}");
    assert_eq!(state["interaction"]["userCode"], "WXYZ-1234", "{started}");
    assert_eq!(
        state["interaction"]["url"], "https://auth.example.invalid/device",
        "{started}"
    );
    assert_eq!(mesh.b.fake.auth_starts(), 1, "the flow runs on Mac B");
    assert_eq!(mesh.a.fake.auth_starts(), 0, "Mac A never runs it");

    // The remote providers feed shows the waiting flow (the flow UI in Mac A's window).
    let shown = read_until(&mut ws, |v| {
        v["type"] == "providers"
            && v["subId"] == "prov-b"
            && v["providers"].as_array().is_some_and(|list| {
                list.iter()
                    .any(|p| p["instanceId"] == "codex" && p["authFlow"]["phase"] == "waiting")
            })
    })
    .await;
    assert_eq!(shown["machine"], remote_machine());

    // B's own window with the same key is a new request there, not A's deduped answer.
    let local_same_key = mesh
        .b
        .host
        .command(ClientFrame::ProviderAuthStart {
            machine: None,
            req_id: "r".into(),
            client_request_id: "k-start".into(),
            instance_id: "codex".into(),
            method_id: Some("device".into()),
        })
        .await
        .unwrap();
    assert_ne!(
        local_same_key.deduped,
        Some(true),
        "keys are scoped per sending machine"
    );

    // The person types an API key at home: it reaches Mac B's driver once and is never echoed.
    send_json(
        &mut ws,
        json!({
            "type": "provider_auth_respond", "reqId": "respond-1", "clientRequestId": "k-respond",
            "instanceId": "codex", "flowId": "flow-1", "interactionId": "creds-1",
            "response": { "type": "credentials", "values": { "apiKey": SECRET } },
            "machine": remote_machine()
        }),
    )
    .await;
    let answered = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "respond-1"
    })
    .await;
    assert_eq!(answered["ok"], true, "{answered}");
    assert!(
        !answered.to_string().contains(SECRET),
        "never echoed: {answered}"
    );
    assert_eq!(
        mesh.b.fake.auth_responses(),
        vec![(
            "flow-1".to_owned(),
            "creds-1".to_owned(),
            vec!["apiKey".to_owned()]
        )]
    );
    assert!(
        mesh.a.fake.auth_responses().is_empty(),
        "never answered on Mac A"
    );
    let mut on_a = Vec::new();
    files_containing(mesh.a._dir.path(), SECRET, &mut on_a);
    assert!(
        on_a.is_empty(),
        "the key is never written on Mac A: {on_a:?}"
    );

    // Sign-out from Mac A's window runs Mac B's driver (the fake driver has no sign-out of its own,
    // so B answers with its refusal; what matters is where it ran).
    send_json(
        &mut ws,
        json!({
            "type": "provider_auth_logout", "reqId": "logout-1", "clientRequestId": "k-logout",
            "instanceId": "codex", "machine": remote_machine()
        }),
    )
    .await;
    let logout = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "logout-1"
    })
    .await;
    assert_eq!(logout["error"]["reason"], "not_available", "{logout}");
    assert_eq!(mesh.b.fake.logouts(), 1);
    assert_eq!(mesh.a.fake.logouts(), 0);

    mesh.close().await;
}

/// A provider missing on Mac B is installed there from Mac A's window; A's window sees the
/// install progress and then B reports the provider installed and ready to sign in.
#[tokio::test]
async fn remote_install_runs_on_the_owner_and_it_reports_ready() {
    let mesh = Mesh::new().await;
    mesh.b
        .fake
        .set_provider_setup(None, Some(install_state("downloading")));
    mesh.b.fake.set_probe(Ok(probe(false)));
    refresh_local(&mesh.b.host, "b-refresh").await;
    let mut ws = mesh.connect().await;
    send_json(
        &mut ws,
        json!({"type": "subscribe_providers", "subId": "prov-b", "machine": remote_machine()}),
    )
    .await;
    let missing = read_until(&mut ws, |v| {
        v["type"] == "providers"
            && v["subId"] == "prov-b"
            && v["providers"].as_array().is_some_and(|list| {
                list.iter()
                    .any(|p| p["instanceId"] == "codex" && p["probe"]["installed"] == false)
            })
    })
    .await;
    let codex = missing["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["instanceId"] == "codex")
        .unwrap();
    assert_eq!(codex["setup"]["canInstall"], true, "{codex}");

    send_json(
        &mut ws,
        json!({
            "type": "provider_install_start", "reqId": "install-1", "clientRequestId": "k-install",
            "instanceId": "codex", "machine": remote_machine()
        }),
    )
    .await;
    let started = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "install-1"
    })
    .await;
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(started["value"]["installState"]["phase"], "downloading");
    assert!(
        mesh.a.fake.install_updates().is_none(),
        "nothing installs on Mac A"
    );

    mesh.b.fake.set_probe(Ok(probe(true)));
    mesh.b
        .fake
        .install_updates()
        .expect("the install runs on Mac B")
        .send(install_state("succeeded"))
        .unwrap();
    read_until(&mut ws, |v| {
        v["type"] == "providers"
            && v["subId"] == "prov-b"
            && v["providers"].as_array().is_some_and(|list| {
                list.iter().any(|p| {
                    p["instanceId"] == "codex"
                        && p["probe"]["installed"] == true
                        && p["install"]["phase"] == "succeeded"
                })
            })
    })
    .await;

    mesh.close().await;
}

/// A peer that lost the trust to start threads on Mac B cannot sign in there or answer a sign-in
/// (the typed key never reaches B's driver). Install and sign-out ride the settings path and its
/// `ManageSettings` gate (remote_settings.rs tests).
#[tokio::test]
async fn a_peer_without_control_threads_is_refused_and_nothing_runs() {
    let mesh = Mesh::new().await;
    mesh.b
        .fake
        .set_provider_setup(Some((sign_in_methods(), device_code_start("codex"))), None);
    mesh.b.fake.set_probe(Ok(probe(true)));
    refresh_local(&mesh.b.host, "b-refresh").await;
    mesh.access.deny_capability_for_test(
        "node-a",
        goat2_host::ws::peer::PeerCapability::ControlThreads,
    );
    let mut ws = mesh.connect().await;
    for (req, frame) in [
        (
            "deny-auth",
            json!({"type": "provider_auth_start", "reqId": "deny-auth", "clientRequestId": "k1",
                "instanceId": "codex", "machine": remote_machine()}),
        ),
        (
            "deny-respond",
            json!({"type": "provider_auth_respond", "reqId": "deny-respond", "clientRequestId": "k2",
                "instanceId": "codex", "flowId": "flow-1", "interactionId": "creds-1",
                "response": { "type": "credentials", "values": { "apiKey": SECRET } },
                "machine": remote_machine()}),
        ),
    ] {
        send_json(&mut ws, frame).await;
        let res = read_until(&mut ws, |v| {
            v["type"] == "command_result" && v["reqId"] == req
        })
        .await;
        assert_eq!(res["ok"], false, "{res}");
        assert!(!res.to_string().contains(SECRET), "{res}");
    }
    assert_eq!(mesh.b.fake.auth_starts(), 0);
    assert!(mesh.b.fake.auth_responses().is_empty());
    mesh.close().await;
}

/// An owner that serves remote settings but not provider steps (an older GOAT 2).
struct SettingsOnlyPeerDialer {
    requests: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait]
impl PeerDialer for SettingsOnlyPeerDialer {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        if host != "device-b" {
            return Err(RemoteDialError::UnknownPeer(host.to_owned()));
        }
        let (client, server) = tokio::io::duplex(1 << 16);
        let requests = self.requests.clone();
        tokio::spawn(async move {
            let Ok(mut ws) = tokio_tungstenite::accept_async(server).await else {
                return;
            };
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: vec![
                        "cards".into(),
                        MESH_CAP_REMOTE_DISPATCH.into(),
                        goat2_host::ws::peer::MESH_CAP_UI_REMOTE_SETTINGS.into(),
                    ],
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
            while let Some(Ok(message)) = ws.next().await {
                if matches!(message, Message::Text(_)) {
                    requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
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
async fn an_older_owner_is_refused_before_anything_is_sent() {
    let a = open_test_host("device-a", "Mac A").await;
    let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    a.host.set_peer_dialer(Arc::new(SettingsOnlyPeerDialer {
        requests: requests.clone(),
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;

    send_json(
        &mut ws,
        json!({
            "type": "provider_auth_respond", "reqId": "old-1", "clientRequestId": "k-old",
            "instanceId": "codex", "flowId": "flow-1", "interactionId": "creds-1",
            "response": { "type": "credentials", "values": { "apiKey": SECRET } },
            "machine": remote_machine()
        }),
    )
    .await;
    let res = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "old-1"
    })
    .await;
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["error"]["reason"], "remote_outdated", "{res}");
    assert_eq!(
        res["error"]["message"],
        "Mac B runs an older GOAT 2; update it to install or sign in to providers there from this machine",
        "{res}"
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        requests.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "no request (and no typed key) reaches an older owner"
    );
    a.host.shutdown().await;
    server.abort();
}

/// A provider step that names another machine never runs locally when it reaches the host
/// without being routed (defense in depth, as for settings); phones keep it desktop-only.
#[tokio::test]
async fn a_direct_host_command_naming_another_machine_is_refused() {
    let mesh = Mesh::new().await;
    mesh.a
        .fake
        .set_provider_setup(Some((sign_in_methods(), device_code_start("codex"))), None);
    let frame: ClientFrame = serde_json::from_value(json!({
        "type": "provider_auth_start", "reqId": "direct-1", "clientRequestId": "direct-k1",
        "instanceId": "codex", "machine": remote_machine()
    }))
    .unwrap();
    assert_eq!(phone_frame_policy(&frame), PhoneFramePolicy::LocalUiOnly);
    let refused = mesh.a.host.command(frame).await;
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(mesh.a.fake.auth_starts(), 0);
    mesh.close().await;
}

/// CLI update, a pasted sign-in address and a registry binary uninstall picked for Mac B run on Mac
/// B (`UiProviderFlow`): its answer and its refusals come back, and nothing runs on Mac A.
#[tokio::test]
async fn remote_update_complete_and_uninstall_run_on_the_owner() {
    let mesh = Mesh::new().await;
    mesh.b
        .fake
        .set_provider_setup(Some((sign_in_methods(), device_code_start("codex"))), None);
    mesh.b.fake.set_probe(Ok(probe(true)));
    refresh_local(&mesh.b.host, "b-refresh").await;
    let mut ws = mesh.connect().await;
    subscribe_remote_providers(&mut ws, "prov-b").await;

    // No install recipe on Mac B's stand-in engine: Mac B's own refusal comes back.
    send_json(
        &mut ws,
        json!({"type": "update_provider", "reqId": "upd-1", "clientRequestId": "k-upd",
            "instanceId": "codex", "machine": remote_machine()}),
    )
    .await;
    let update = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "upd-1"
    })
    .await;
    assert_eq!(update["ok"], false, "{update}");
    assert_eq!(
        update["error"]["message"],
        "This provider does not support one-click updates."
    );

    send_json(
        &mut ws,
        json!({"type": "provider_auth_start", "reqId": "start-1", "clientRequestId": "k-start",
            "instanceId": "codex", "machine": remote_machine()}),
    )
    .await;
    let started = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "start-1"
    })
    .await;
    let flow = started["value"]["authState"]["flowId"]
        .as_str()
        .unwrap()
        .to_owned();
    send_json(
        &mut ws,
        json!({"type": "provider_auth_complete", "reqId": "done-1", "clientRequestId": "k-done",
            "instanceId": "codex", "flowId": flow, "machine": remote_machine(),
            "callbackUrl": "http://localhost:1455/auth/callback?code=CODE-remote-3a&state=s1"}),
    )
    .await;
    let done = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "done-1"
    })
    .await;
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["value"]["authState"]["phase"], "verifying");
    assert_eq!(mesh.b.fake.auth_completions(), vec![flow]);
    assert!(
        mesh.a.fake.auth_completions().is_empty(),
        "nothing finishes on Mac A"
    );

    // Mac B has no ACP registry in this mesh: its refusal comes back, it never runs on Mac A.
    send_json(
        &mut ws,
        json!({"type": "uninstall_acp_registry_managed_binary", "reqId": "un-1",
            "clientRequestId": "k-un", "agentId": "example-agent", "machine": remote_machine()}),
    )
    .await;
    let uninstall = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "un-1"
    })
    .await;
    assert_eq!(uninstall["ok"], false, "{uninstall}");

    mesh.close().await;
}

fn free_loopback_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn browser_loopback_start(
    instance: &str,
    port: u16,
    state: &str,
) -> goat2_contracts::ProviderAuthState {
    let auth_url = format!(
        "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A{port}%2Fauth%2Fcallback&state={state}"
    );
    serde_json::from_value(json!({
        "instanceId": instance, "phase": "waiting", "flowId": "flow-relay-1",
        "authorizationUrl": auth_url,
        "expiresAt": null, "message": null,
        "interaction": {
            "type": "browser", "id": "flow-relay-1",
            "url": auth_url, "requiresConsent": false, "acceptsCallback": true
        }
    }))
    .unwrap()
}

async fn raw_http_request(port: u16, request: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect to home loopback relay");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut buf)).await;
    String::from_utf8_lossy(&buf).into_owned()
}

/// Home-host automatic remote loopback relay E2E over Pen 2 (P1-2, P1-3):
/// 1. Local UI connection A starts a NEW remote browser flow -> `authFlowCreated: true` and
///    `loopbackRelay: "active"`.
/// 2. Bad Host header, wrong state, non-GET, and `/favicon.ico` are rejected NON-CONSUMINGLY.
/// 3. Valid callback GET on `127.0.0.1:<port>` is forwarded once over Pen 2 as
///    `ProviderAuthComplete` to Mac B, and the listener port closes immediately.
/// 4. Passive subscriber and second connection (`authFlowCreated: false`) NEVER arm a listener.
/// 5. Closing the owner UI WebSocket immediately tears down any armed loopback listener.
#[tokio::test]
async fn remote_automatic_loopback_relay_e2e_enforces_ownership_ssrf_and_teardown() {
    let mesh = Mesh::new().await;
    let port = free_loopback_port();
    mesh.b.fake.set_provider_setup(
        Some((
            sign_in_methods(),
            browser_loopback_start("codex", port, "nonce-e2e-1"),
        )),
        None,
    );
    mesh.b.fake.set_probe(Ok(probe(true)));
    refresh_local(&mesh.b.host, "b-refresh-relay").await;

    // Passive connection subscribes BEFORE any sign-in starts: must NOT arm any listener.
    let mut passive_ws = mesh.connect().await;
    subscribe_remote_providers(&mut passive_ws, "prov-passive").await;
    assert!(
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err(),
        "passive observer must never arm a loopback relay listener"
    );

    // Owner connection starts the flow explicitly with methodId "chatgpt".
    let mut owner_ws = mesh.connect().await;
    subscribe_remote_providers(&mut owner_ws, "prov-owner").await;
    send_json(
        &mut owner_ws,
        json!({
            "type": "provider_auth_start", "reqId": "relay-start-1", "clientRequestId": "k-relay-start-1",
            "instanceId": "codex", "methodId": "chatgpt", "machine": remote_machine()
        }),
    )
    .await;
    let started = read_until(&mut owner_ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "relay-start-1"
    })
    .await;
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(started["value"]["authFlowCreated"], true, "{started}");
    assert_eq!(
        started["value"]["authState"]["loopbackRelay"], "active",
        "{started}"
    );

    // Second connection calling provider_auth_start gets authFlowCreated: false (cannot hijack).
    send_json(
        &mut passive_ws,
        json!({
            "type": "provider_auth_start", "reqId": "relay-start-2", "clientRequestId": "k-relay-start-2",
            "instanceId": "codex", "methodId": "chatgpt", "machine": remote_machine()
        }),
    )
    .await;
    let joined = read_until(&mut passive_ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "relay-start-2"
    })
    .await;
    assert_eq!(joined["ok"], true, "{joined}");
    assert_eq!(joined["value"]["authFlowCreated"], false, "{joined}");

    // Bad Host header, wrong state, POST, and favicon must be rejected WITHOUT consuming the slot.
    let bad_host = raw_http_request(
        port,
        "GET /auth/callback?code=c1&state=nonce-e2e-1 HTTP/1.1\r\nHost: evil.example:1455\r\n\r\n",
    )
    .await;
    assert!(bad_host.starts_with("HTTP/1.1 400 "), "{bad_host}");

    let wrong_state = raw_http_request(
        port,
        &format!(
            "GET /auth/callback?code=c1&state=wrong HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"
        ),
    )
    .await;
    assert!(wrong_state.starts_with("HTTP/1.1 400 "), "{wrong_state}");

    let bad_method = raw_http_request(
        port,
        &format!("POST /auth/callback?code=c1&state=nonce-e2e-1 HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"),
    )
    .await;
    assert!(bad_method.starts_with("HTTP/1.1 405 "), "{bad_method}");

    let favicon = raw_http_request(
        port,
        &format!("GET /favicon.ico HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"),
    )
    .await;
    assert!(favicon.starts_with("HTTP/1.1 404 "), "{favicon}");
    assert!(mesh.b.fake.auth_completions().is_empty());

    // Valid callback lands, forwards once to Mac B, and responds with CSP-locked HTML.
    let ok_resp = raw_http_request(
        port,
        &format!(
            "GET /auth/callback?code=secret-e2e&state=nonce-e2e-1 HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"
        ),
    )
    .await;
    assert!(ok_resp.starts_with("HTTP/1.1 200 OK"), "{ok_resp}");
    assert!(
        ok_resp.contains("Content-Security-Policy: default-src 'none'"),
        "{ok_resp}"
    );
    assert_eq!(mesh.b.fake.auth_completions(), vec!["flow-relay-1"]);
    assert!(mesh.a.fake.auth_completions().is_empty());
    // Listener port is released immediately after single use.
    assert!(
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err()
    );

    // Now test WS-drop teardown: cancel flow, start a new flow on port2, drop owner WS, verify port2 closes.
    send_json(
        &mut owner_ws,
        json!({
            "type": "provider_auth_cancel", "reqId": "c-1", "clientRequestId": "k-c-1",
            "instanceId": "codex", "flowId": "flow-relay-1", "machine": remote_machine()
        }),
    )
    .await;
    let _ = read_until(&mut owner_ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "c-1"
    })
    .await;

    let port2 = free_loopback_port();
    let mut start2 = browser_loopback_start("codex", port2, "nonce-e2e-2");
    start2.flow_id = Some("flow-relay-2".into());
    mesh.b
        .fake
        .set_provider_setup(Some((sign_in_methods(), start2)), None);
    send_json(
        &mut owner_ws,
        json!({
            "type": "provider_auth_start", "reqId": "relay-start-3", "clientRequestId": "k-relay-start-3",
            "instanceId": "codex", "methodId": "chatgpt", "machine": remote_machine()
        }),
    )
    .await;
    let started2 = read_until(&mut owner_ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "relay-start-3"
    })
    .await;
    assert_eq!(started2["value"]["authState"]["loopbackRelay"], "active");
    // Drop the owner WebSocket -> UiConnGuard::drop tears down the relay listener.
    drop(owner_ws);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if std::net::TcpListener::bind(("127.0.0.1", port2)).is_ok() {
                break;
            }
            // discipline-allow: test-fixed-sleep poll interval inside a bounded wait for loopback relay port release
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("dropping owner WebSocket must release the loopback relay port");

    // Busy-port test: occupy port3 before starting -> loopbackRelay must report "portBusy".
    let busy_guard = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port3 = busy_guard.local_addr().unwrap().port();
    let mut start3 = browser_loopback_start("codex", port3, "nonce-e2e-3");
    start3.flow_id = Some("flow-relay-3".into());
    mesh.b
        .fake
        .set_provider_setup(Some((sign_in_methods(), start3)), None);
    let mut owner_ws3 = mesh.connect().await;
    send_json(
        &mut owner_ws3,
        json!({
            "type": "provider_auth_cancel", "reqId": "c-2", "clientRequestId": "k-c-2",
            "instanceId": "codex", "flowId": "flow-relay-2", "machine": remote_machine()
        }),
    )
    .await;
    let _ = read_until(&mut owner_ws3, |v| {
        v["type"] == "command_result" && v["reqId"] == "c-2"
    })
    .await;
    send_json(
        &mut owner_ws3,
        json!({
            "type": "provider_auth_start", "reqId": "relay-start-4", "clientRequestId": "k-relay-start-4",
            "instanceId": "codex", "methodId": "chatgpt", "machine": remote_machine()
        }),
    )
    .await;
    let started3 = read_until(&mut owner_ws3, |v| {
        v["type"] == "command_result" && v["reqId"] == "relay-start-4"
    })
    .await;
    assert_eq!(started3["value"]["authState"]["loopbackRelay"], "portBusy");
    drop(busy_guard);
    mesh.close().await;
}
