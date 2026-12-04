//! Two-host integration tests for machine-scoped remote settings and providers
//! over authenticated Pen 2 peer RPC (`/mesh/rpc`, `PeerRpcBody::UiSettings`) and
//! streaming (`/mesh/panel_stream`, `MESH_CAP_UI_REMOTE_SETTINGS`).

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
        Arc::new(fake),
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    host.set_machine(serde_json::from_value(json!({"nodeId": device, "name": name})).unwrap());
    host.start(&[]).await.unwrap();
    TestHost { host, _dir: dir }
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

    // Refresh remote providers: a fresh `providers` frame MUST arrive before `command_result`.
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
    let mut saw_providers_before_result = false;
    let refresh_res = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let v: Value = serde_json::from_str(&text).unwrap();
            if v["type"] == "providers" && v["subId"] == "prov-remote" {
                assert_eq!(v["machine"], remote_machine(), "{v}");
                saw_providers_before_result = true;
            }
            if v["type"] == "command_result" && v["reqId"] == "ref-p1" {
                return v;
            }
        }
        panic!("socket closed before refresh_providers command_result");
    })
    .await
    .expect("timed out waiting for refresh_providers");
    assert_eq!(refresh_res["ok"], true, "{refresh_res}");
    assert!(
        saw_providers_before_result,
        "refresh_providers must flush a providers frame before command_result"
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
