//! Two-host integration tests for machine-scoped remote settings and providers
//! over authenticated Pen 2 peer RPC (`/mesh/rpc`, `PeerRpcBody::UiSettings`) and
//! streaming (`/mesh/panel_stream`, `MESH_CAP_UI_REMOTE_SETTINGS`).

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
    MESH_CAP_REMOTE_DISPATCH, Peer, PeerAccess, PeerIo, PeerRole, peer_io, peer_router, serve_peers,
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
    fn watch_settings(&self) -> Option<watch::Receiver<HostSettings>> {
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
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into());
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
    dialer: Arc<LoopbackDialer>,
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

#[tokio::test]
async fn host_status_advertises_remote_settings_capability() {
    let mesh = Mesh::new().await;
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
    assert_eq!(frame["remoteSettings"], true, "{frame}");
    // Clients send provider setup for another machine only to a host that says it forwards it.
    assert_eq!(frame["remoteProviderSetup"], true, "{frame}");
    mesh.close().await;
}

#[tokio::test]
async fn remote_settings_subscription_and_update_only_change_target_machine() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;

    send_json(
        &mut ws,
        json!({"type": "subscribe_settings", "subId": "sub-local"}),
    )
    .await;
    let local_initial = read_until(&mut ws, |v| {
        v["type"] == "settings" && v["subId"] == "sub-local"
    })
    .await;
    assert!(local_initial.get("machine").is_none(), "{local_initial}");
    assert_eq!(local_initial["settings"]["computerUseEnabled"], true);

    send_json(
        &mut ws,
        json!({"type": "subscribe_settings", "subId": "sub-remote", "machine": remote_machine()}),
    )
    .await;
    let remote_initial = read_until(&mut ws, |v| {
        v["type"] == "settings" && v["subId"] == "sub-remote"
    })
    .await;
    assert_eq!(
        remote_initial["machine"],
        remote_machine(),
        "{remote_initial}"
    );
    assert_eq!(remote_initial["settings"]["computerUseEnabled"], true);

    // Update settings on remote machine B only.
    send_json(
        &mut ws,
        json!({
            "type": "update_settings",
            "reqId": "upd-1",
            "clientRequestId": "upd-key-1",
            "computerUseEnabled": false,
            "newWorktreesStartFromOrigin": false,
            "machine": remote_machine()
        }),
    )
    .await;
    let res = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "upd-1"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");

    // Remote subscription sees live updated settings with machine echoed.
    let remote_updated = read_until(&mut ws, |v| {
        v["type"] == "settings"
            && v["subId"] == "sub-remote"
            && v["settings"]["computerUseEnabled"] == false
    })
    .await;
    assert_eq!(remote_updated["machine"], remote_machine());
    assert_eq!(
        remote_updated["settings"]["newWorktreesStartFromOrigin"],
        false
    );

    // Local host A stayed untouched; remote host B changed.
    let local_settings = WsHost::watch_settings(&mesh.a.host)
        .unwrap()
        .borrow()
        .clone();
    let remote_settings = WsHost::watch_settings(&mesh.b.host)
        .unwrap()
        .borrow()
        .clone();
    assert!(local_settings.computer_use_enabled);
    assert!(local_settings.new_worktrees_start_from_origin);
    assert!(!remote_settings.computer_use_enabled);
    assert!(!remote_settings.new_worktrees_start_from_origin);

    // Idempotent retry with the same clientRequestId succeeds cleanly.
    send_json(
        &mut ws,
        json!({
            "type": "update_settings",
            "reqId": "upd-1-retry",
            "clientRequestId": "upd-key-1",
            "computerUseEnabled": false,
            "newWorktreesStartFromOrigin": false,
            "machine": remote_machine()
        }),
    )
    .await;
    let retry = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "upd-1-retry"
    })
    .await;
    assert_eq!(retry["ok"], true, "{retry}");

    mesh.close().await;
}

#[tokio::test]
async fn remote_providers_set_binary_path_secret_env_refresh_and_delete() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;

    send_json(
        &mut ws,
        json!({"type": "subscribe_providers", "subId": "prov-remote", "machine": remote_machine()}),
    )
    .await;
    let initial = read_until(&mut ws, |v| {
        v["type"] == "providers" && v["subId"] == "prov-remote"
    })
    .await;
    assert_eq!(initial["machine"], remote_machine(), "{initial}");

    // Add a remote provider instance with binaryPath and a secret environment variable.
    let secret_val = "sk-remote-settings-super-secret-value";
    send_json(
        &mut ws,
        json!({
            "type": "set_provider_instance",
            "reqId": "set-p1",
            "clientRequestId": "set-p1-key",
            "instanceId": "codex-remote",
            "driver": "codex",
            "enabled": true,
            "displayName": "Studio Codex",
            "config": { "binaryPath": "/opt/homebrew/bin/codex" },
            "environment": [{ "name": "MY_REMOTE_TOKEN", "value": secret_val, "sensitive": true }],
            "machine": remote_machine()
        }),
    )
    .await;
    let set_res = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "set-p1"
    })
    .await;
    assert_eq!(set_res["ok"], true, "{set_res}");
    assert!(
        !set_res.to_string().contains(secret_val),
        "secret env value must never echo in command_result"
    );

    // Remote providers subscription sees the new instance (names only, never secret value).
    let updated = read_until(&mut ws, |v| {
        v["type"] == "providers"
            && v["subId"] == "prov-remote"
            && v["providers"]
                .as_array()
                .is_some_and(|list| list.iter().any(|p| p["instanceId"] == "codex-remote"))
    })
    .await;
    assert_eq!(updated["machine"], remote_machine());
    assert!(
        !updated.to_string().contains(secret_val),
        "secret env value must never appear in providers frame"
    );
    let entry = updated["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["instanceId"] == "codex-remote")
        .unwrap();
    assert_eq!(entry["displayName"], "Studio Codex");
    assert!(
        entry["config"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k == "binaryPath"),
        "{entry}"
    );
    assert!(
        entry["environment"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k == "MY_REMOTE_TOKEN"),
        "{entry}"
    );

    // Local host A does not have codex-remote.
    let local_providers = mesh.a.host.current_providers().unwrap_or_default();
    assert!(
        !local_providers
            .iter()
            .any(|p| p.instance_id.as_str() == "codex-remote")
    );

    // Refresh remote providers after bumping Mac B's probe version: the `providers` frame
    // immediately before `command_result` MUST already carry the new "2.0.0" probe version
    // (freshness, not just any earlier frame), and no stale "1.0.0" frame may follow.
    mesh.b.fake.set_probe_for(
        "codex-remote",
        Ok(serde_json::from_value(json!({
            "installed": true,
            "version": "2.0.0",
            "status": "ready",
            "auth": { "status": "authenticated", "type": "chatgpt" },
            "models": [],
            "checkedAt": "2026-12-04T01:00:00Z"
        }))
        .unwrap()),
    );
    send_json(
        &mut ws,
        json!({
            "type": "refresh_providers",
            "reqId": "ref-p1",
            "clientRequestId": "ref-p1-key",
            "instanceId": "codex-remote",
            "machine": remote_machine()
        }),
    )
    .await;
    let mut last_providers_before_result: Option<Value> = None;
    let refresh_res = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let v: Value = serde_json::from_str(&text).unwrap();
            if v["type"] == "providers" && v["subId"] == "prov-remote" {
                assert_eq!(v["machine"], remote_machine(), "{v}");
                last_providers_before_result = Some(v);
            } else if v["type"] == "command_result" && v["reqId"] == "ref-p1" {
                return v;
            }
        }
        panic!("socket closed before refresh_providers command_result");
    })
    .await
    .expect("timed out waiting for refresh_providers");
    assert_eq!(refresh_res["ok"], true, "{refresh_res}");
    let fresh_frame = last_providers_before_result
        .expect("refresh_providers must flush a providers frame before command_result");
    let refreshed_version = fresh_frame["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["instanceId"] == "codex-remote")
        .and_then(|p| p["probe"]["version"].as_str());
    assert_eq!(
        refreshed_version,
        Some("2.0.0"),
        "providers frame before command_result must carry refreshed probe: {fresh_frame}"
    );

    // Delete the added remote provider instance.
    send_json(
        &mut ws,
        json!({
            "type": "delete_provider_instance",
            "reqId": "del-p1",
            "clientRequestId": "del-p1-key",
            "instanceId": "codex-remote",
            "machine": remote_machine()
        }),
    )
    .await;
    let del_res = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "del-p1"
    })
    .await;
    assert_eq!(del_res["ok"], true, "{del_res}");
    let after_delete = read_until(&mut ws, |v| {
        v["type"] == "providers"
            && v["subId"] == "prov-remote"
            && v["providers"]
                .as_array()
                .is_some_and(|list| !list.iter().any(|p| p["instanceId"] == "codex-remote"))
    })
    .await;
    assert_eq!(after_delete["machine"], remote_machine());

    mesh.close().await;
}

#[tokio::test]
async fn remote_settings_denies_worker_voter_phone_and_revoked_peers() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;

    for (label, role) in [
        ("worker", PeerRole::Worker),
        ("voter", PeerRole::Voter),
        ("phone", PeerRole::Phone),
    ] {
        mesh.access.set_member_role("node-a", role);
        let req_id = format!("deny-{label}");
        send_json(
            &mut ws,
            json!({
                "type": "update_settings",
                "reqId": req_id,
                "clientRequestId": format!("key-{label}"),
                "computerUseEnabled": false,
                "machine": remote_machine()
            }),
        )
        .await;
        let denied = read_until(&mut ws, |v| {
            v["type"] == "command_result" && v["reqId"] == req_id
        })
        .await;
        assert_eq!(denied["ok"], false, "{label} must be denied: {denied}");

        let sub_id = format!("sub-deny-{label}");
        send_json(
            &mut ws,
            json!({
                "type": "subscribe_settings",
                "subId": sub_id,
                "machine": remote_machine()
            }),
        )
        .await;
        let err = read_until(&mut ws, |v| v["type"] == "error" && v["subId"] == sub_id).await;
        assert!(
            err["code"] == "remote_unreachable" || err["code"] == "not_allowed",
            "{label} stream must fail closed: {err}"
        );
    }

    // Revoked full peer is also denied.
    mesh.access.set_member_role("node-a", PeerRole::Peer);
    mesh.access.revoke_member("node-a");
    send_json(
        &mut ws,
        json!({
            "type": "update_settings",
            "reqId": "deny-revoked",
            "clientRequestId": "key-revoked",
            "computerUseEnabled": false,
            "machine": remote_machine()
        }),
    )
    .await;
    let revoked_res = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "deny-revoked"
    })
    .await;
    assert_eq!(revoked_res["ok"], false, "{revoked_res}");

    // Host B settings remained untouched throughout.
    assert!(
        WsHost::watch_settings(&mesh.b.host)
            .unwrap()
            .borrow()
            .computer_use_enabled
    );

    mesh.close().await;
}

#[tokio::test]
async fn direct_host_command_and_phone_policy_refuse_remote_settings_fail_closed() {
    let mesh = Mesh::new().await;

    // Direct Host::command with remote machine refuses fail-closed instead of mutating local host.
    let remote_update: ClientFrame = serde_json::from_value(json!({
        "type": "update_settings",
        "reqId": "direct-1",
        "clientRequestId": "direct-k1",
        "computerUseEnabled": false,
        "machine": remote_machine()
    }))
    .unwrap();
    let err = mesh.a.host.command(remote_update).await.unwrap_err();
    assert_eq!(err.reason, "invalid_request", "{err:?}");
    assert!(
        WsHost::watch_settings(&mesh.a.host)
            .unwrap()
            .borrow()
            .computer_use_enabled
    );

    // Phone policy: local subscribe_settings/subscribe_providers/refresh_providers allowed under
    // orchestration:read, but ANY machine-targeted settings/provider frame is LocalUiOnly.
    let local_sub: ClientFrame =
        serde_json::from_value(json!({"type": "subscribe_settings", "subId": "s"})).unwrap();
    assert_eq!(
        phone_frame_policy(&local_sub),
        PhoneFramePolicy::Scope("orchestration:read")
    );
    for raw in [
        json!({"type": "subscribe_settings", "subId": "s", "machine": remote_machine()}),
        json!({"type": "subscribe_providers", "subId": "p", "machine": remote_machine()}),
        json!({"type": "refresh_providers", "reqId": "r", "clientRequestId": "c", "machine": remote_machine()}),
        json!({"type": "update_settings", "reqId": "r", "clientRequestId": "c", "computerUseEnabled": false, "machine": remote_machine()}),
        json!({"type": "set_provider_instance", "reqId": "r", "clientRequestId": "c", "instanceId": "codex", "driver": "codex", "enabled": true, "machine": remote_machine()}),
        json!({"type": "delete_provider_instance", "reqId": "r", "clientRequestId": "c", "instanceId": "codex-2", "machine": remote_machine()}),
    ] {
        let frame: ClientFrame = serde_json::from_value(raw).unwrap();
        assert_eq!(phone_frame_policy(&frame), PhoneFramePolicy::LocalUiOnly);
    }

    mesh.close().await;
}

/// Dialer serving a minimal peer speaking `MeshHello` WITHOUT `ui_remote_settings/1`.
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
                    capabilities: vec!["cards".into(), MESH_CAP_REMOTE_DISPATCH.into()],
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
            while ws.next().await.is_some() {}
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
async fn outdated_peer_without_ui_remote_settings_returns_remote_outdated() {
    let a = open_test_host("device-a", "Mac A").await;
    a.host.set_peer_dialer(Arc::new(OutdatedPeerDialer));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;

    // Unary RPC returns remote_outdated with exact actionable message.
    send_json(
        &mut ws,
        json!({
            "type": "update_settings",
            "reqId": "outdated-1",
            "clientRequestId": "outdated-k1",
            "computerUseEnabled": false,
            "machine": remote_machine()
        }),
    )
    .await;
    let res = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "outdated-1"
    })
    .await;
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["error"]["reason"], "remote_outdated", "{res}");
    assert_eq!(
        res["error"]["message"], "Mac B runs an older GOAT 2; update it to change its settings",
        "{res}"
    );

    // Streaming subscribe_settings also returns remote_outdated.
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_settings",
            "subId": "outdated-sub",
            "machine": remote_machine()
        }),
    )
    .await;
    let err = read_until(&mut ws, |v| {
        v["type"] == "error" && v["subId"] == "outdated-sub"
    })
    .await;
    assert_eq!(err["code"], "remote_outdated", "{err}");
    assert_eq!(
        err["message"], "Mac B runs an older GOAT 2; update it to change its settings",
        "{err}"
    );

    a.host.shutdown().await;
    server.abort();
}

/// Dialer serving a peer that advertises `ui_remote_settings/1` but closes the RPC stream right
/// after reading the request (simulating a mid-flight network drop during a mutating write).
struct DropAfterReceiveDialer;

#[async_trait]
impl PeerDialer for DropAfterReceiveDialer {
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
            // Read one request frame, then drop without replying.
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
async fn offline_peer_returns_remote_unreachable_and_mid_flight_write_drop_returns_unknown_outcome()
{
    let mesh = Mesh::new().await;
    mesh.dialer
        .online
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let mut ws = mesh.connect().await;

    send_json(
        &mut ws,
        json!({
            "type": "subscribe_settings",
            "subId": "offline-sub",
            "machine": remote_machine()
        }),
    )
    .await;
    let err = read_until(&mut ws, |v| {
        v["type"] == "error" && v["subId"] == "offline-sub"
    })
    .await;
    assert_eq!(err["code"], "remote_unreachable", "{err}");
    assert_eq!(err["message"], "Mac B is offline or unreachable", "{err}");

    send_json(
        &mut ws,
        json!({
            "type": "refresh_providers",
            "reqId": "offline-ref",
            "clientRequestId": "offline-ref-k",
            "machine": remote_machine()
        }),
    )
    .await;
    let ref_err = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "offline-ref"
    })
    .await;
    assert_eq!(ref_err["ok"], false, "{ref_err}");
    assert_eq!(
        ref_err["error"]["reason"], "remote_unreachable",
        "{ref_err}"
    );
    assert_eq!(
        ref_err["error"]["message"], "Mac B is offline or unreachable",
        "{ref_err}"
    );

    // Swap in a dialer that drops the socket after receiving a mutating write.
    mesh.a
        .host
        .set_peer_dialer(Arc::new(DropAfterReceiveDialer));
    send_json(
        &mut ws,
        json!({
            "type": "update_settings",
            "reqId": "drop-upd",
            "clientRequestId": "drop-upd-k",
            "computerUseEnabled": false,
            "machine": remote_machine()
        }),
    )
    .await;
    let drop_res = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "drop-upd"
    })
    .await;
    assert_eq!(drop_res["ok"], false, "{drop_res}");
    assert_eq!(drop_res["error"]["reason"], "unknown_outcome", "{drop_res}");
    assert_eq!(drop_res["error"]["retryable"], true, "{drop_res}");
    assert!(
        drop_res["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("retry with the same request key"),
        "{drop_res}"
    );

    mesh.close().await;
}

/// Scripted peer dialer for refresh ordering, invalid replies, and mid-refresh stream drop.
struct ScriptedRefreshFaultDialer {
    mode: std::sync::atomic::AtomicU8,
}

impl ScriptedRefreshFaultDialer {
    const INVALID_RPC_REPLY: u8 = 1;
    const DROP_PANEL_ON_REFRESH: u8 = 2;
    const INVALID_PANEL_REPLY: u8 = 3;
    const STALE_THEN_FRESH_SINGLE_STREAM: u8 = 4;
}

#[async_trait]
impl PeerDialer for ScriptedRefreshFaultDialer {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        if host != "device-b" {
            return Err(RemoteDialError::UnknownPeer(host.to_owned()));
        }
        let mode = self.mode.load(std::sync::atomic::Ordering::SeqCst);
        let (client, server) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let mut path = String::new();
            // tokio_tungstenite::accept_hdr_async's Callback trait fixes Err = ErrorResponse.
            #[allow(clippy::result_large_err)]
            let capture_path =
                |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                 res: tokio_tungstenite::tungstenite::handshake::server::Response| {
                    path = req.uri().path().to_owned();
                    Ok(res)
                };
            let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(server, capture_path).await else {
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
            if path == "/mesh/cards" {
                while ws.next().await.is_some() {}
                return;
            }
            if path == "/mesh/rpc" && mode == ScriptedRefreshFaultDialer::INVALID_RPC_REPLY {
                if let Some(Ok(Message::Text(text))) = ws.next().await {
                    let req: Value = serde_json::from_str(&text).unwrap();
                    let req_id = req["reqId"].as_str().unwrap().to_owned();
                    let bad = json!({
                        "reqId": req_id,
                        "ok": true,
                        "value": { "Ok": { "unexpected": true } }
                    });
                    let _ = ws.send(Message::Text(bad.to_string().into())).await;
                }
                while ws.next().await.is_some() {}
                return;
            }
            if path == "/mesh/panel_stream" {
                let mut current_sub = String::new();
                while let Some(Ok(Message::Text(text))) = ws.next().await {
                    let frame: Value = serde_json::from_str(&text).unwrap();
                    if frame["type"] == "subscribe_providers" {
                        current_sub = frame["subId"].as_str().unwrap().to_owned();
                        let initial = json!({
                            "type": "providers",
                            "subId": current_sub,
                            "providers": [{
                                "instanceId": "codex",
                                "driver": "codex",
                                "enabled": true,
                                "probe": {
                                    "installed": true,
                                    "version": "1.0.0",
                                    "status": "ready",
                                    "auth": { "status": "authenticated", "type": "chatgpt" },
                                    "models": [],
                                    "checkedAt": "2026-12-04T00:00:00Z"
                                }
                            }],
                            "providerHandoff": false
                        });
                        let _ = ws.send(Message::Text(initial.to_string().into())).await;
                    } else if frame["type"] == "refresh_providers" {
                        if mode == ScriptedRefreshFaultDialer::DROP_PANEL_ON_REFRESH {
                            return;
                        }
                        if mode == ScriptedRefreshFaultDialer::INVALID_PANEL_REPLY {
                            let req_id = frame["reqId"].as_str().unwrap();
                            let bad = json!({
                                "type": "command_result",
                                "reqId": req_id,
                                "ok": true,
                                "value": "not-an-object"
                            });
                            let _ = ws.send(Message::Text(bad.to_string().into())).await;
                            return;
                        }
                        if mode == ScriptedRefreshFaultDialer::STALE_THEN_FRESH_SINGLE_STREAM {
                            let req_id = frame["reqId"].as_str().unwrap();
                            // Older frame already in flight before refresh completed, followed by
                            // the post-refresh snapshot and command_result on the same FIFO stream.
                            let stale = json!({
                                "type": "providers",
                                "subId": current_sub,
                                "providers": [{
                                    "instanceId": "codex",
                                    "driver": "codex",
                                    "enabled": true,
                                    "probe": {
                                        "installed": true,
                                        "version": "1.0.0",
                                        "status": "ready",
                                        "auth": { "status": "authenticated", "type": "chatgpt" },
                                        "models": [],
                                        "checkedAt": "2026-12-04T00:00:00Z"
                                    }
                                }],
                                "providerHandoff": false
                            });
                            let fresh = json!({
                                "type": "providers",
                                "subId": current_sub,
                                "providers": [{
                                    "instanceId": "codex",
                                    "driver": "codex",
                                    "enabled": true,
                                    "probe": {
                                        "installed": true,
                                        "version": "2.0.0",
                                        "status": "ready",
                                        "auth": { "status": "authenticated", "type": "chatgpt" },
                                        "models": [],
                                        "checkedAt": "2026-12-04T01:00:00Z"
                                    }
                                }],
                                "providerHandoff": false
                            });
                            let ok = json!({
                                "type": "command_result",
                                "reqId": req_id,
                                "ok": true,
                                "value": {}
                            });
                            let _ = ws.send(Message::Text(stale.to_string().into())).await;
                            let _ = ws.send(Message::Text(fresh.to_string().into())).await;
                            let _ = ws.send(Message::Text(ok.to_string().into())).await;
                        }
                    }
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
async fn remote_refresh_rejects_invalid_reply_drops_and_preserves_single_stream_order() {
    let mesh = Mesh::new().await;
    let fault = Arc::new(ScriptedRefreshFaultDialer {
        mode: std::sync::atomic::AtomicU8::new(ScriptedRefreshFaultDialer::INVALID_RPC_REPLY),
    });
    mesh.a.host.set_peer_dialer(fault.clone());
    let mut ws = mesh.connect().await;

    // 1. Unsubscribed refresh over /mesh/rpc receiving an invalid reply MUST return ok: false.
    send_json(
        &mut ws,
        json!({
            "type": "refresh_providers",
            "reqId": "bad-rpc-ref",
            "clientRequestId": "bad-rpc-ref-k",
            "machine": remote_machine()
        }),
    )
    .await;
    let res = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "bad-rpc-ref"
    })
    .await;
    assert_eq!(
        res["ok"], false,
        "invalid refresh_providers RPC reply must never silently succeed: {res}"
    );
    assert_eq!(res["error"]["reason"], "internal", "{res}");

    // 2. Subscribed refresh travels over the same /mesh/panel_stream: stale frame drains BEFORE
    //    fresh frame, fresh frame drains BEFORE command_result, and nothing stale follows.
    fault.mode.store(
        ScriptedRefreshFaultDialer::STALE_THEN_FRESH_SINGLE_STREAM,
        std::sync::atomic::Ordering::SeqCst,
    );
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_providers",
            "subId": "sub-order",
            "machine": remote_machine()
        }),
    )
    .await;
    let _ = read_until(&mut ws, |v| {
        v["type"] == "providers" && v["subId"] == "sub-order"
    })
    .await;
    send_json(
        &mut ws,
        json!({
            "type": "refresh_providers",
            "reqId": "order-ref",
            "clientRequestId": "order-ref-k",
            "machine": remote_machine()
        }),
    )
    .await;
    let mut versions_seen = Vec::new();
    let order_res = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let v: Value = serde_json::from_str(&text).unwrap();
            if v["type"] == "providers"
                && v["subId"] == "sub-order"
                && let Some(ver) = v["providers"][0]["probe"]["version"].as_str()
            {
                versions_seen.push(ver.to_owned());
            }
            if v["type"] == "command_result" && v["reqId"] == "order-ref" {
                return v;
            }
        }
        panic!("closed before order-ref");
    })
    .await
    .expect("timed out waiting for order-ref");
    assert_eq!(order_res["ok"], true, "{order_res}");
    assert_eq!(
        versions_seen,
        vec!["1.0.0".to_owned(), "2.0.0".to_owned()],
        "older frame must precede fresh frame before command_result"
    );
    send_json(
        &mut ws,
        json!({ "type": "unsubscribe", "subId": "sub-order" }),
    )
    .await;

    // 3. Subscribed refresh over /mesh/panel_stream where peer drops mid-refresh MUST fail.
    fault.mode.store(
        ScriptedRefreshFaultDialer::DROP_PANEL_ON_REFRESH,
        std::sync::atomic::Ordering::SeqCst,
    );
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_providers",
            "subId": "sub-drop-ref",
            "machine": remote_machine()
        }),
    )
    .await;
    let _ = read_until(&mut ws, |v| {
        v["type"] == "providers" && v["subId"] == "sub-drop-ref"
    })
    .await;
    send_json(
        &mut ws,
        json!({
            "type": "refresh_providers",
            "reqId": "drop-stream-ref",
            "clientRequestId": "drop-stream-ref-k",
            "machine": remote_machine()
        }),
    )
    .await;
    let drop_res = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "drop-stream-ref"
    })
    .await;
    assert_eq!(
        drop_res["ok"], false,
        "dropped panel stream mid-refresh must never silently succeed: {drop_res}"
    );
    assert_eq!(
        drop_res["error"]["reason"], "remote_unreachable",
        "{drop_res}"
    );

    // 4. Subscribed refresh over /mesh/panel_stream receiving malformed command_result MUST fail.
    fault.mode.store(
        ScriptedRefreshFaultDialer::INVALID_PANEL_REPLY,
        std::sync::atomic::Ordering::SeqCst,
    );
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_providers",
            "subId": "sub-bad-ref",
            "machine": remote_machine()
        }),
    )
    .await;
    let _ = read_until(&mut ws, |v| {
        v["type"] == "providers" && v["subId"] == "sub-bad-ref"
    })
    .await;
    send_json(
        &mut ws,
        json!({
            "type": "refresh_providers",
            "reqId": "bad-stream-ref",
            "clientRequestId": "bad-stream-ref-k",
            "machine": remote_machine()
        }),
    )
    .await;
    let bad_res = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "bad-stream-ref"
    })
    .await;
    assert_eq!(
        bad_res["ok"], false,
        "invalid panel stream command_result must fail: {bad_res}"
    );

    mesh.close().await;
}

#[tokio::test]
async fn remote_settings_caps_subs_handles_duplicate_unsubscribe_and_live_role_downgrade() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;

    // 1. Open 16 remote settings subscriptions (per-UI connection cap).
    for i in 0..16 {
        let sub_id = format!("cap-sub-{i}");
        send_json(
            &mut ws,
            json!({
                "type": "subscribe_settings",
                "subId": sub_id,
                "machine": remote_machine()
            }),
        )
        .await;
        let _ = read_until(&mut ws, |v| v["type"] == "settings" && v["subId"] == sub_id).await;
    }

    // 2. 17th distinct remote subscription MUST be rejected with bad_frame.
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_settings",
            "subId": "cap-sub-overflow",
            "machine": remote_machine()
        }),
    )
    .await;
    let overflow = read_until(&mut ws, |v| {
        v["type"] == "error" && v["subId"] == "cap-sub-overflow"
    })
    .await;
    assert_eq!(overflow["code"], "bad_frame", "{overflow}");

    // 3. Re-subscribing an existing sub_id replaces in place even at the cap.
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_settings",
            "subId": "cap-sub-0",
            "machine": remote_machine()
        }),
    )
    .await;
    let replaced = read_until(&mut ws, |v| {
        v["type"] == "settings" && v["subId"] == "cap-sub-0"
    })
    .await;
    assert_eq!(replaced["machine"], remote_machine());

    // 4. Unsubscribing frees a slot so a new remote subscription succeeds.
    send_json(
        &mut ws,
        json!({ "type": "unsubscribe", "subId": "cap-sub-1" }),
    )
    .await;
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_settings",
            "subId": "cap-sub-freed",
            "machine": remote_machine()
        }),
    )
    .await;
    let freed = read_until(&mut ws, |v| {
        v["type"] == "settings" && v["subId"] == "cap-sub-freed"
    })
    .await;
    assert_eq!(freed["machine"], remote_machine());

    // 5. Live role downgrade from Peer -> Worker immediately closes the open settings stream
    //    fail-closed (terminating `cap-sub-freed` with an error) and blocks further updates.
    mesh.access.set_member_role("node-a", PeerRole::Worker);
    let downgrade_err = read_until(&mut ws, |v| {
        v["type"] == "error" && v["subId"] == "cap-sub-freed"
    })
    .await;
    assert!(
        matches!(
            downgrade_err["code"].as_str(),
            Some("remote_unreachable" | "not_allowed")
        ),
        "downgrading peer from Peer to Worker must terminate open settings sub fail-closed: {downgrade_err}"
    );
    // Subsequent local settings change on Mac B must never reach Mac A; re-subscribing fails closed.
    mesh.b
        .host
        .command(ClientFrame::UpdateSettings {
            github_account_choices: None,
            github_account_choice_patch: None,
            req_id: "local-b-after-downgrade".into(),
            client_request_id: "local-b-after-downgrade".into(),
            provider_order: None,
            machine: None,
            goat_bot_alerts: None,
            storage_cleanup: None,
            worktree_cleanup: None,
            snooze_presets: None,
            snooze_limited_threads: None,
            auto_resume_limited_threads: None,
            sidebar_auto_settle_on_merge: None,
            sidebar_auto_settle_keep_pull_requests: None,
            keep_awake_while_agents_work: None,
            lan_connections: None,
            automatic_runtime_updates: None,
            automatic_server_updates: None,
            computer_use_enabled: Some(false),
            cua_strict_input_guards: None,
            show_agent_cursor: None,
            cursor_name_label: None,
            cursor_window_border: None,
            new_worktrees_start_from_origin: None,
            text_generation_model_selection: None,
            source_control_writing_style: None,
            source_control_custom_instructions: None,
            follow_change_request_templates: None,
            thread_title_instructions: None,
            disabled_global_skills: None,
            agent_tool_listing: None,
            enable_agent_theme_writes: None,
            disabled_built_in_skills: None,
            memory_enabled: None,
            memory_sync_enabled: None,
            memory_episodic_retention: None,
            memory_dream_enabled: None,
            memory_dream_require_l1_approval: None,
            memory_semantic_enabled: None,
            automatic_git_fetch_interval: None,
        })
        .await
        .unwrap();
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_settings",
            "subId": "cap-sub-after-downgrade",
            "machine": remote_machine()
        }),
    )
    .await;
    let resub_err = read_until(&mut ws, |v| {
        assert!(
            !(v["type"] == "settings" && v["subId"] == "cap-sub-freed"),
            "revoked settings stream must never deliver post-downgrade updates: {v}"
        );
        v["type"] == "error" && v["subId"] == "cap-sub-after-downgrade"
    })
    .await;
    assert_eq!(resub_err["code"], "remote_unreachable", "{resub_err}");

    drop(ws);
    mesh.close().await;
}

/// Deterministic barrier dialer that proves a `subscribe_providers` arriving *while*
/// `refresh_providers` is already in flight (both in the 0-stream `/mesh/rpc` fallback case
/// and in the sibling-stream case) still completes its post-refresh FIFO barrier BEFORE
/// `command_result` reaches the UI socket, with zero stale frames following `command_result`.
struct ConcurrentLateSubscribeDialer {
    rpc_received: Arc<tokio::sync::Notify>,
    allow_rpc_reply: Arc<tokio::sync::Notify>,
    first_panel_refresh_received: Arc<tokio::sync::Notify>,
    allow_first_panel_refresh_reply: Arc<tokio::sync::Notify>,
    panel_refreshes_seen: Arc<std::sync::atomic::AtomicUsize>,
    version_is_fresh: Arc<std::sync::atomic::AtomicBool>,
}

impl ConcurrentLateSubscribeDialer {
    fn provider_frame(sub_id: &str, version: &str) -> Value {
        json!({
            "type": "providers",
            "subId": sub_id,
            "providers": [{
                "instanceId": "codex",
                "driver": "codex",
                "enabled": true,
                "probe": {
                    "installed": true,
                    "version": version,
                    "status": "ready",
                    "auth": { "status": "authenticated", "type": "chatgpt" },
                    "models": [],
                    "checkedAt": "2026-12-04T00:00:00Z"
                }
            }],
            "providerHandoff": false
        })
    }
}

#[async_trait]
impl PeerDialer for ConcurrentLateSubscribeDialer {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        if host != "device-b" {
            return Err(RemoteDialError::UnknownPeer(host.to_owned()));
        }
        let rpc_received = self.rpc_received.clone();
        let allow_rpc_reply = self.allow_rpc_reply.clone();
        let first_panel_refresh_received = self.first_panel_refresh_received.clone();
        let allow_first_panel_refresh_reply = self.allow_first_panel_refresh_reply.clone();
        let panel_refreshes_seen = self.panel_refreshes_seen.clone();
        let version_is_fresh = self.version_is_fresh.clone();
        let (client, server) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let mut path = String::new();
            #[allow(clippy::result_large_err)]
            let capture_path =
                |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                 res: tokio_tungstenite::tungstenite::handshake::server::Response| {
                    path = req.uri().path().to_owned();
                    Ok(res)
                };
            let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(server, capture_path).await else {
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
            if path == "/mesh/cards" {
                while ws.next().await.is_some() {}
                return;
            }
            if path == "/mesh/rpc" {
                if let Some(Ok(Message::Text(text))) = ws.next().await {
                    let req: Value = serde_json::from_str(&text).unwrap();
                    let req_id = req["reqId"].as_str().unwrap().to_owned();
                    rpc_received.notify_one();
                    allow_rpc_reply.notified().await;
                    version_is_fresh.store(true, std::sync::atomic::Ordering::SeqCst);
                    let ok = json!({
                        "reqId": req_id,
                        "ok": true,
                        "value": {
                            "Ok": {
                                "providers": [],
                                "providerHandoff": false,
                                "value": {}
                            }
                        }
                    });
                    let _ = ws.send(Message::Text(ok.to_string().into())).await;
                }
                while ws.next().await.is_some() {}
                return;
            }
            if path == "/mesh/panel_stream" {
                let mut current_sub = String::new();
                while let Some(Ok(Message::Text(text))) = ws.next().await {
                    let frame: Value = serde_json::from_str(&text).unwrap();
                    if frame["type"] == "subscribe_providers" {
                        current_sub = frame["subId"].as_str().unwrap().to_owned();
                        let ver = if version_is_fresh.load(std::sync::atomic::Ordering::SeqCst) {
                            "2.0.0"
                        } else {
                            "1.0.0"
                        };
                        let initial = Self::provider_frame(&current_sub, ver);
                        let _ = ws.send(Message::Text(initial.to_string().into())).await;
                    } else if frame["type"] == "refresh_providers" {
                        let req_id = frame["reqId"].as_str().unwrap().to_owned();
                        let idx =
                            panel_refreshes_seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        if current_sub == "sib-1" && idx == 1 {
                            first_panel_refresh_received.notify_one();
                            allow_first_panel_refresh_reply.notified().await;
                            version_is_fresh.store(true, std::sync::atomic::Ordering::SeqCst);
                        }
                        let fresh = Self::provider_frame(&current_sub, "2.0.0");
                        let ok = json!({
                            "type": "command_result",
                            "reqId": req_id,
                            "ok": true,
                            "value": {}
                        });
                        let _ = ws.send(Message::Text(fresh.to_string().into())).await;
                        let _ = ws.send(Message::Text(ok.to_string().into())).await;
                    }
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
async fn remote_refresh_flushes_concurrent_late_subscribe_before_command_result() {
    let mesh = Mesh::new().await;
    let dialer = Arc::new(ConcurrentLateSubscribeDialer {
        rpc_received: Arc::new(tokio::sync::Notify::new()),
        allow_rpc_reply: Arc::new(tokio::sync::Notify::new()),
        first_panel_refresh_received: Arc::new(tokio::sync::Notify::new()),
        allow_first_panel_refresh_reply: Arc::new(tokio::sync::Notify::new()),
        panel_refreshes_seen: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        version_is_fresh: Arc::new(std::sync::atomic::AtomicBool::new(false)),
    });
    mesh.a.host.set_peer_dialer(dialer.clone());
    let mut ws = mesh.connect().await;

    // Scenario A: refresh starts with 0 streams (/mesh/rpc fallback), and `late-sub` opens
    // WHILE the RPC is still in flight and receives an older "1.0.0" initial snapshot.
    // `late-sub` MUST receive the flushed "2.0.0" frame BEFORE `command_result` arrives!
    send_json(
        &mut ws,
        json!({
            "type": "refresh_providers",
            "reqId": "late-rpc-ref",
            "clientRequestId": "late-rpc-ref-k",
            "machine": remote_machine()
        }),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(5), dialer.rpc_received.notified())
        .await
        .expect("rpc refresh did not reach peer");

    send_json(
        &mut ws,
        json!({
            "type": "subscribe_providers",
            "subId": "late-sub",
            "machine": remote_machine()
        }),
    )
    .await;
    let initial_late = read_until(&mut ws, |v| {
        v["type"] == "providers" && v["subId"] == "late-sub"
    })
    .await;
    assert_eq!(initial_late["providers"][0]["probe"]["version"], "1.0.0");

    // Now allow the in-flight RPC refresh to complete on the peer.
    dialer.allow_rpc_reply.notify_one();

    let mut late_sub_fresh_before_result = false;
    let rpc_res = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let v: Value = serde_json::from_str(&text).unwrap();
            if v["type"] == "providers" && v["subId"] == "late-sub" {
                if v["providers"][0]["probe"]["version"] == "2.0.0" {
                    late_sub_fresh_before_result = true;
                }
            } else if v["type"] == "command_result" && v["reqId"] == "late-rpc-ref" {
                return v;
            }
        }
        panic!("socket closed before late-rpc-ref");
    })
    .await
    .expect("timed out waiting for late-rpc-ref");
    assert_eq!(rpc_res["ok"], true, "{rpc_res}");
    assert!(
        late_sub_fresh_before_result,
        "late subscribe registered during /mesh/rpc refresh must flush 2.0.0 before command_result"
    );

    // Drain via a local ping/pong roundtrip and verify NO stale 1.0.0 frame follows command_result.
    send_json(
        &mut ws,
        json!({ "type": "unsubscribe", "subId": "late-sub" }),
    )
    .await;
    send_json(
        &mut ws,
        json!({ "type": "subscribe_settings", "subId": "drain-a" }),
    )
    .await;
    let _ = read_until(&mut ws, |v| {
        assert!(
            !(v["type"] == "providers"
                && v["subId"] == "late-sub"
                && v["providers"][0]["probe"]["version"] == "1.0.0"),
            "stale 1.0.0 frame arrived after command_result: {v}"
        );
        v["type"] == "settings" && v["subId"] == "drain-a"
    })
    .await;

    // Scenario B: `sib-1` is open when refresh starts, and `sib-2` subscribes WHILE `sib-1`'s
    // refresh is in flight (getting stale 1.0.0). Both `sib-1` AND `sib-2` MUST flush 2.0.0
    // before `command_result` reaches the UI socket.
    dialer
        .version_is_fresh
        .store(false, std::sync::atomic::Ordering::SeqCst);
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_providers",
            "subId": "sib-1",
            "machine": remote_machine()
        }),
    )
    .await;
    let init_sib1 = read_until(&mut ws, |v| {
        v["type"] == "providers" && v["subId"] == "sib-1"
    })
    .await;
    assert_eq!(init_sib1["providers"][0]["probe"]["version"], "1.0.0");

    send_json(
        &mut ws,
        json!({
            "type": "refresh_providers",
            "reqId": "sib-ref",
            "clientRequestId": "sib-ref-k",
            "machine": remote_machine()
        }),
    )
    .await;
    tokio::time::timeout(
        Duration::from_secs(5),
        dialer.first_panel_refresh_received.notified(),
    )
    .await
    .expect("sib-1 refresh did not reach peer");

    // Register sib-2 while sib-1's refresh is in flight.
    send_json(
        &mut ws,
        json!({
            "type": "subscribe_providers",
            "subId": "sib-2",
            "machine": remote_machine()
        }),
    )
    .await;
    let init_sib2 = read_until(&mut ws, |v| {
        v["type"] == "providers" && v["subId"] == "sib-2"
    })
    .await;
    assert_eq!(init_sib2["providers"][0]["probe"]["version"], "1.0.0");

    // Release sib-1's refresh reply; fixed-point barrier must flush sib-2 too before command_result.
    dialer.allow_first_panel_refresh_reply.notify_one();

    let mut sib1_fresh = false;
    let mut sib2_fresh = false;
    let sib_res = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let v: Value = serde_json::from_str(&text).unwrap();
            if v["type"] == "providers" && v["providers"][0]["probe"]["version"] == "2.0.0" {
                if v["subId"] == "sib-1" {
                    sib1_fresh = true;
                } else if v["subId"] == "sib-2" {
                    sib2_fresh = true;
                }
            } else if v["type"] == "command_result" && v["reqId"] == "sib-ref" {
                return v;
            }
        }
        panic!("socket closed before sib-ref");
    })
    .await
    .expect("timed out waiting for sib-ref");
    assert_eq!(sib_res["ok"], true, "{sib_res}");
    assert!(sib1_fresh, "sib-1 must receive 2.0.0 before command_result");
    assert!(
        sib2_fresh,
        "concurrently registered sib-2 must receive 2.0.0 before command_result"
    );

    drop(ws);
    mesh.close().await;
}

fn provider_install_state(phase: &str) -> goat2_contracts::ProviderInstallState {
    serde_json::from_value(json!({
        "driver": "codex", "operationId": "op-1", "phase": phase, "downloadedBytes": 0,
        "totalBytes": null, "version": "0.169.0", "installedVersion": "1.0.0", "canRemove": false,
        "message": null
    }))
    .unwrap()
}

/// Owner rule #7: install, reinstall and cancel of a provider on another machine run there,
/// and the person watches the progress live through that machine's providers feed.
#[tokio::test]
async fn remote_provider_install_runs_on_target_and_progress_streams_home() {
    let mesh = Mesh::new().await;
    mesh.b
        .fake
        .set_provider_setup(None, Some(provider_install_state("downloading")));
    let mut ws = mesh.connect().await;
    send_json(
        &mut ws,
        json!({"type": "subscribe_providers", "subId": "prov-setup", "machine": remote_machine()}),
    )
    .await;
    read_until(&mut ws, |v| {
        v["type"] == "providers" && v["subId"] == "prov-setup"
    })
    .await;

    send_json(
        &mut ws,
        json!({
            "type": "provider_install_start",
            "reqId": "inst-1",
            "clientRequestId": "inst-key-1",
            "instanceId": "codex",
            "machine": remote_machine()
        }),
    )
    .await;
    let started = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "inst-1"
    })
    .await;
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(
        started["value"]["installState"]["phase"], "downloading",
        "{started}"
    );
    assert!(
        mesh.b.fake.install_updates().is_some(),
        "install must start on the target"
    );
    assert!(
        mesh.a.fake.install_updates().is_none(),
        "nothing installs on the home machine"
    );

    // Progress the target reports reaches the home window through the remote providers feed.
    mesh.b
        .fake
        .install_updates()
        .unwrap()
        .send(provider_install_state("succeeded"))
        .unwrap();
    let done = read_until(&mut ws, |v| {
        v["type"] == "providers"
            && v["subId"] == "prov-setup"
            && v["providers"].as_array().is_some_and(|list| {
                list.iter()
                    .any(|p| p["instanceId"] == "codex" && p["install"]["phase"] == "succeeded")
            })
    })
    .await;
    assert_eq!(done["machine"], remote_machine(), "{done}");

    // Cancel names the target's operation and answers from the target.
    send_json(
        &mut ws,
        json!({
            "type": "provider_install_cancel",
            "reqId": "inst-cancel",
            "clientRequestId": "inst-cancel-key",
            "instanceId": "codex",
            "operationId": "op-1",
            "machine": remote_machine()
        }),
    )
    .await;
    let cancelled = read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "inst-cancel"
    })
    .await;
    // The target answers exactly as it does for its own window (this fake driver has no cancel,
    // as no shipping driver has today): the refusal comes from the target, not the home host.
    let local = mesh
        .b
        .host
        .command(ClientFrame::ProviderInstallCancel {
            req_id: "r".into(),
            client_request_id: "local-cancel".into(),
            instance_id: "codex".into(),
            operation_id: "op-1".into(),
            machine: None,
        })
        .await
        .unwrap_err();
    assert_eq!(cancelled["ok"], false, "{cancelled}");
    assert_eq!(cancelled["error"]["reason"], local.reason, "{cancelled}");
    assert_eq!(cancelled["error"]["message"], local.message, "{cancelled}");
    mesh.close().await;
}

#[tokio::test]
async fn remote_provider_sign_out_reaches_only_the_target() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    send_json(
        &mut ws,
        json!({
            "type": "provider_auth_logout",
            "reqId": "out-1",
            "clientRequestId": "out-key-1",
            "instanceId": "codex",
            "machine": remote_machine()
        }),
    )
    .await;
    read_until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "out-1"
    })
    .await;
    assert_eq!(mesh.b.fake.logouts(), 1, "sign-out must run on the target");
    assert_eq!(mesh.a.fake.logouts(), 0, "the home machine stays signed in");

    // Worker, voter and phone peers never get provider setup on the target.
    for (label, role) in [
        ("worker", PeerRole::Worker),
        ("voter", PeerRole::Voter),
        ("phone", PeerRole::Phone),
    ] {
        mesh.access.set_member_role("node-a", role);
        let req_id = format!("out-deny-{label}");
        send_json(
            &mut ws,
            json!({
                "type": "provider_auth_logout",
                "reqId": req_id,
                "clientRequestId": format!("out-deny-key-{label}"),
                "instanceId": "codex",
                "machine": remote_machine()
            }),
        )
        .await;
        let denied = read_until(&mut ws, |v| {
            v["type"] == "command_result" && v["reqId"] == req_id
        })
        .await;
        assert_eq!(denied["ok"], false, "{label} must be denied: {denied}");
    }
    assert_eq!(
        mesh.b.fake.logouts(),
        1,
        "denied peers never reach the target"
    );

    // A phone's own socket refuses provider setup for any machine.
    for raw in [
        json!({"type": "provider_install_start", "reqId": "r", "clientRequestId": "c", "instanceId": "codex", "machine": remote_machine()}),
        json!({"type": "provider_install_cancel", "reqId": "r", "clientRequestId": "c", "instanceId": "codex", "operationId": "op-1", "machine": remote_machine()}),
        json!({"type": "provider_auth_logout", "reqId": "r", "clientRequestId": "c", "instanceId": "codex", "machine": remote_machine()}),
    ] {
        let frame: ClientFrame = serde_json::from_value(raw).unwrap();
        assert_eq!(phone_frame_policy(&frame), PhoneFramePolicy::LocalUiOnly);
    }
    mesh.close().await;
}

/// A target that serves remote settings but not provider setup answers `remote_outdated`
/// before the request leaves this host (an older peer would refuse the whole frame).
#[tokio::test]
async fn provider_setup_on_peer_without_capability_is_remote_outdated() {
    let a = open_test_host("device-a", "Mac A").await;
    a.host.set_peer_dialer(Arc::new(DropAfterReceiveDialer));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    send_json(
        &mut ws,
        json!({
            "type": "provider_install_start",
            "reqId": "old-1",
            "clientRequestId": "old-key-1",
            "instanceId": "codex",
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
    assert!(
        a.fake.install_updates().is_none(),
        "nothing runs on the home machine"
    );
    a.host.shutdown().await;
    server.abort();
}
