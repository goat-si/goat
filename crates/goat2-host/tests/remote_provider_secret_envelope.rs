//! End-to-end two-host Pen 2 security integration tests for Track B P2 PR-9:
//! - `PeerRpcBody::{OpenProviderSecret, AnswerProviderSecret}`
//! - `ui_thread_control.secret_envelopes/2` + `ui_remote_panels.provider_secret_envelope/1`
//! - Strict `remote_api_key_local_only` relaxation ONLY for `secret_envelopes/2` + Pen Lock
//! - Hard refusal on missing Pen Lock, `hub_web_relayed`, and v1 downgrade (`downgrade_refused`)

#![cfg(unix)]

use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    ClientFrame, HostFrame, HostSettings, LogEvent, MachineRef, MeshHello, ProviderAuthPhase,
    RequestId, RequestKind, RequestSecretDelivery, RequestSecretInput, RuntimeMode,
    SECRET_ENVELOPES_V2, SecretRequestAnswer, SecretRequestKindKnown, SecretRouteTrust,
    SecretRouteTrustKind, ThreadId, ThreadKind, TurnItem,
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
use goat2_host::providers::ProviderList;
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{
    MESH_CAP_REMOTE_DISPATCH, MESH_CAP_UI_PROVIDER_SECRET_ENVELOPE,
    MESH_CAP_UI_REMOTE_PROVIDER_FLOWS, MESH_CAP_UI_REMOTE_SETTINGS, MESH_CAP_UI_SECRET_ENVELOPES,
    MESH_CAP_UI_SECRET_ENVELOPES_V2, MESH_CAPABILITIES, Peer, PeerAccess, PeerIo, peer_io,
    peer_router, serve_peers,
};
use goat2_host_mesh::secret_intake::bound::client as bound_client;
use goat2_host_mesh::secret_intake::{IntakeKeys, SecretIntake};
use goat2_host_peer::pen::pen_node;
use goat2_pen_proto::identity::PenIdentity;
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::sync::{broadcast, mpsc, watch};
use tokio_tungstenite::tungstenite::Message;

fn seed_pen_id(seed: u8) -> PenIdentity {
    PenIdentity::from_seeds([seed; 32], [seed.wrapping_add(100); 32]).unwrap()
}

struct FixedKeys(u8);

impl IntakeKeys for FixedKeys {
    fn host_identity(&self) -> Option<PenIdentity> {
        Some(seed_pen_id(self.0))
    }

    fn device_sign_pub(&self, _id: &str, _noise_pub: &str) -> Option<String> {
        None
    }
}

/// Real local Unix socket answering Pen `{"op":"status"}` with `{"locked": <flag>}` at the exact
/// `pen_node(data_dir).socket_path()` queried by `secret_route::pen_locked`.
struct MockPenLock {
    locked: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl MockPenLock {
    fn start(data_dir: &Path, initially_locked: bool) -> Self {
        let node = pen_node(data_dir);
        std::fs::create_dir_all(&node.dir).unwrap();
        let channel_name = if node.channel.proto() == "goat2-pen" {
            "release"
        } else {
            "dev"
        };
        std::fs::write(node.dir.join("channel"), channel_name).unwrap();
        let sock_path = node.socket_path();
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).unwrap();
        let locked = Arc::new(AtomicBool::new(initially_locked));
        let flag = Arc::clone(&locked);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let is_locked = flag.load(Ordering::SeqCst);
                tokio::spawn(async move {
                    let (read, mut write) = tokio::io::split(stream);
                    let mut line = String::new();
                    let _ = BufReader::new(read).read_line(&mut line).await;
                    let reply = format!("{{\"locked\":{is_locked}}}\n");
                    let _ = write.write_all(reply.as_bytes()).await;
                    let _ = write.shutdown().await;
                });
            }
        });
        Self { locked, task }
    }

    fn set_locked(&self, value: bool) {
        self.locked.store(value, Ordering::SeqCst);
    }
}

impl Drop for MockPenLock {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct BoundHost {
    host: Host,
    home_node: String,
    home_device: String,
}

#[async_trait]
impl WsHost for BoundHost {
    fn watch_attention(&self) -> watch::Receiver<u64> {
        WsHost::watch_attention(&self.host)
    }
    fn watch_host_status(&self) -> watch::Receiver<u64> {
        WsHost::watch_host_status(&self.host)
    }
    fn watch_project_clones(&self) -> watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        WsHost::watch_project_clones(&self.host)
    }
    fn watch_projects(&self) -> Result<watch::Receiver<Vec<goat2_contracts::Project>>, String> {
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
        if node == self.home_node {
            Some(self.home_device.clone())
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
    home_node: String,
    target_node: String,
    target_device: String,
}

#[async_trait]
impl PeerDialer for LoopbackDialer {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        (device_id == self.target_device).then(|| self.target_node.clone())
    }

    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        if host != self.target_device && host != self.target_node && host != "Mac B" {
            return Err(RemoteDialError::UnknownPeer(host.to_owned()));
        }
        let (client, server) = tokio::io::duplex(256 * 1024);
        self.streams
            .send((
                peer_io(Vec::new(), server),
                Peer {
                    node_id: self.home_node.clone(),
                    name: "Mac A".into(),
                },
            ))
            .await
            .map_err(|_| RemoteDialError::Unreachable("peer closed".into()))?;
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: self.target_node.clone(),
            peer_name: "Mac B".into(),
            expect_device: Some(self.target_device.clone()),
        })
    }
}

struct TestHost {
    host: Host,
    fake: FakeEngine,
    pen_id: PenIdentity,
    pen_lock: MockPenLock,
    _dir: tempfile::TempDir,
}

async fn open_host(name: &str, seed: u8, pen_locked: bool) -> TestHost {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let pen_id = seed_pen_id(seed);
    let node = pen_id.node_id();
    let pen_lock = MockPenLock::start(&path, pen_locked);

    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        .with_peer_tools(Arc::new(goat2_host_mcp_dispatch::McpDispatch))
        .with_ws_remote(Arc::new(goat2_host_ws::WsRemoteDispatch));
    opts.memory_sample = Duration::from_secs(3600);
    opts.grant_wait = Duration::ZERO;
    let store = LaneAStore::open(&path).unwrap().0;
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    fake.set_probe(Ok(serde_json::from_value(json!({
        "installed": true,
        "version": "1.0.0",
        "status": "ready",
        "auth": { "status": "unauthenticated", "type": "api_key" },
        "models": [{
            "slug": "test-model",
            "name": "test-model",
            "isCustom": false,
            "isDefault": true,
            "capabilities": null
        }],
        "checkedAt": "2026-12-29T00:00:00Z"
    }))
    .unwrap()));
    fake.set_provider_setup(
        Some((
            vec![
                serde_json::from_value(json!({
                    "id": "api-key",
                    "name": "API Key",
                    "description": null,
                    "type": "agent"
                }))
                .unwrap(),
            ],
            serde_json::from_value(json!({
                "instanceId": "codex",
                "phase": "waiting",
                "flowId": "flow-1",
                "authorizationUrl": null,
                "expiresAt": null,
                "message": null,
                "interaction": {
                    "type": "credentials",
                    "id": "creds-1",
                    "fields": [{ "name": "apiKey", "label": "API Key", "secret": true }]
                }
            }))
            .unwrap(),
        )),
        None,
    );
    fake.set_auth_respond_answer(Some("flow-1"), ProviderAuthPhase::Succeeded);

    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    let intake = Arc::new(SecretIntake::open_in(&path, Box::new(FixedKeys(seed))));
    assert!(host.set_secret_intake(intake));
    host.set_machine(MachineRef {
        node_id: node.clone(),
        name: name.to_owned(),
    });
    host.start(&[]).await.unwrap();
    host.command(ClientFrame::RefreshProviders {
        cwd: None,
        req_id: format!("init-{seed}"),
        client_request_id: format!("init-{seed}"),
        instance_id: None,
        refresh_models: Some(true),
        machine: None,
    })
    .await
    .unwrap();
    TestHost {
        host,
        fake,
        pen_id,
        pen_lock,
        _dir: dir,
    }
}

async fn start_running_thread(h: &TestHost, title: &str) -> (ThreadId, Caller) {
    let created = h
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            req_id: format!("thr-{title}"),
            client_request_id: format!("thr-{title}"),
            kind: ThreadKind::User,
            title: Some(title.to_owned()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(goat2_contracts::ModelSelection {
                instance_id: goat2_contracts::ProviderInstanceId::new("codex"),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: Some("go".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
        })
        .await
        .expect("start thread");
    let thread_id = created.thread_id.expect("thread id");
    let caller = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let token = h.fake.calls().into_iter().rev().find_map(|c| match c {
                FakeCall::Start {
                    thread_id: tid,
                    mcp_token,
                    ..
                } if tid == thread_id => Some(mcp_token),
                _ => None,
            });
            if let Some(token) = token
                && let Some(grant) = h.host.mcp().grant(&token)
                && let Ok(caller) = h.host.mcp().caller(&grant).await
            {
                return caller;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("caller active");
    (thread_id, caller)
}

/// Seeds a local human-entered `SecretRef` in Home's `SecretRequests` via real `handoff.create` +
/// `ClientFrame::AnswerSecretRequest`.
async fn seed_secret_ref(
    host: &Host,
    thread_id: &ThreadId,
    caller: &Caller,
    value: &str,
) -> String {
    let req_key = format!("seed-{}", uuid::Uuid::new_v4().simple());
    let (host_c, caller_c) = (host.clone(), caller.clone());
    let waiting = tokio::spawn(async move {
        host_c
            .mcp()
            .handoff_create(
                &caller_c,
                RequestSecretInput {
                    kind: Some(SecretRequestKindKnown::Secret),
                    label: "Provider API key".into(),
                    reason: "Remote provider setup".into(),
                    placeholder: None,
                    delivery: Some(RequestSecretDelivery::SecretRef),
                    origin: None,
                    timeout_ms: Some(30_000),
                    client_request_id: Some(req_key),
                    wait: None,
                },
            )
            .await
    });

    let (mut live, _) = host.watch_thread(thread_id);
    let request_id: RequestId = tokio::time::timeout(Duration::from_secs(5), async {
        if let Some(open) = host.store().fold(thread_id).and_then(|f| {
            f.open_requests
                .into_iter()
                .find(|r| r.kind == RequestKind::Secret)
        }) {
            return open.request_id;
        }
        loop {
            if let ThreadLive::Line(line) = live.recv().await.unwrap()
                && let LogEvent::RequestOpened(opened) = &line.event
                && opened.kind == RequestKind::Secret
            {
                return opened.request_id.clone();
            }
        }
    })
    .await
    .expect("secret request opened");

    let ans_key = format!("ans-{}", uuid::Uuid::new_v4().simple());
    host.command(ClientFrame::AnswerSecretRequest {
        req_id: ans_key.clone(),
        client_request_id: ans_key,
        thread_id: thread_id.clone(),
        machine: None,
        request_id,
        answer: SecretRequestAnswer::Save {
            secret: value.to_owned(),
        },
    })
    .await
    .expect("answer accepted");

    let delivered = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("waiting handoff woke")
        .unwrap();
    match delivered {
        SurfaceResult::Ok { value, .. } => value["secretRef"]
            .as_str()
            .expect("secretRef returned")
            .to_owned(),
        other => panic!("expected saved surface result, got {other:?}"),
    }
}

fn files_containing(dir: &Path, needle: &str, hits: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            files_containing(&p, needle, hits);
        } else if let Ok(bytes) = std::fs::read(&p)
            && String::from_utf8_lossy(&bytes).contains(needle)
        {
            hits.push(p.display().to_string());
        }
    }
}

#[test]
fn mesh_capabilities_advertise_secret_envelopes_v2_and_provider_secret_envelope_v1() {
    assert!(MESH_CAPABILITIES.contains(&SECRET_ENVELOPES_V2));
    assert!(MESH_CAPABILITIES.contains(&MESH_CAP_UI_SECRET_ENVELOPES_V2));
    assert!(MESH_CAPABILITIES.contains(&MESH_CAP_UI_PROVIDER_SECRET_ENVELOPE));
}

#[test]
fn hub_web_relayed_and_pen_lock_off_routes_are_strictly_refused() {
    let hub_web = SecretRouteTrust {
        kind: SecretRouteTrustKind::HubWebRelayed,
        target_machine: "Mac B".into(),
        pen_lock_required: Some(true),
        pen_lock_enabled: Some(true),
        pq_negotiated: None,
        hub_name: Some("Mac A".into()),
        file_ttl_seconds: None,
    };
    assert!(bound_client::check_sender_route(&hub_web).is_err());

    let no_lock = SecretRouteTrust {
        kind: SecretRouteTrustKind::PenRelaySealed,
        target_machine: "Mac B".into(),
        pen_lock_required: Some(true),
        pen_lock_enabled: Some(false),
        pq_negotiated: None,
        hub_name: None,
        file_ttl_seconds: None,
    };
    assert!(bound_client::check_sender_route(&no_lock).is_err());

    let locked = SecretRouteTrust {
        pen_lock_enabled: Some(true),
        ..no_lock
    };
    assert!(bound_client::check_sender_route(&locked).is_ok());
}

#[tokio::test]
async fn remote_provider_api_key_succeeds_only_with_v2_and_pen_lock_and_refuses_downgrade() {
    const API_KEY_CANARY: &str = "sk-live-ucp-pr9-canary-948271";

    let a = open_host("Mac A", 31, true).await;
    let b = open_host("Mac B", 32, true).await;
    let home_node = a.pen_id.node_id();
    let target_node = b.pen_id.node_id();

    let members: BTreeSet<String> = [home_node.clone(), target_node.clone()]
        .into_iter()
        .collect();
    b.host
        .secret_intake()
        .unwrap()
        .compare_nodes(&members, b.host.secret_now_ms());

    let bound = Arc::new(BoundHost {
        host: b.host.clone(),
        home_node: home_node.clone(),
        home_device: home_node.clone(),
    });
    let access = PeerAccess::new(&target_node);
    access.set_members(members);
    let (streams, rx) = mpsc::channel(64);
    let peer_server = tokio::spawn(serve_peers(
        rx,
        peer_router(bound.clone(), access.clone(), WsOptions::default()),
    ));
    let dialer = Arc::new(LoopbackDialer {
        streams,
        home_node: home_node.clone(),
        target_node: target_node.clone(),
        target_device: target_node.clone(),
    });
    a.host.set_peer_dialer(dialer);

    // Start provider auth flow on target Mac B.
    let started = b
        .host
        .command(ClientFrame::ProviderAuthStart {
            req_id: "start-b".into(),
            client_request_id: "k-start-b".into(),
            instance_id: "codex".into(),
            method_id: Some("api-key".into()),
            machine: None,
        })
        .await
        .expect("auth start on B");
    assert_eq!(
        started.auth_state.as_ref().map(|s| s.phase.clone()),
        Some(ProviderAuthPhase::Waiting)
    );

    // Create a local running caller thread on Mac A.
    let (thread_id, caller) = start_running_thread(&a, "provider-setup").await;

    // 1. Sender Pen Lock OFF -> strictly refused with remote_api_key_local_only!
    a.pen_lock.set_locked(false);
    let ref_off_a = seed_secret_ref(&a.host, &thread_id, &caller, API_KEY_CANARY).await;
    let res = a
        .host
        .mcp()
        .dispatch_extra(
            &caller,
            "provider.auth_respond",
            json!({
                "host": target_node,
                "instanceId": "codex",
                "flowId": "flow-1",
                "interactionId": "creds-1",
                "responseKind": "secret_ref",
                "fieldName": "apiKey",
                "secretRef": ref_off_a,
                "clientRequestId": "resp-pen-off-a"
            }),
        )
        .await
        .expect("provider.auth_respond handled");
    let v = serde_json::to_value(&res).unwrap();
    assert_eq!(v["status"], "error", "{v}");
    assert_eq!(v["error"]["reason"], "remote_api_key_local_only", "{v}");
    assert!(b.fake.auth_responses().is_empty());

    // 2. Sender Pen Lock ON, Target Pen Lock OFF -> strictly refused with remote_api_key_local_only!
    a.pen_lock.set_locked(true);
    b.pen_lock.set_locked(false);
    let res = a
        .host
        .mcp()
        .dispatch_extra(
            &caller,
            "provider.auth_respond",
            json!({
                "host": target_node,
                "instanceId": "codex",
                "flowId": "flow-1",
                "interactionId": "creds-1",
                "responseKind": "secret_ref",
                "fieldName": "apiKey",
                "secretRef": ref_off_a,
                "clientRequestId": "resp-pen-off-b"
            }),
        )
        .await
        .expect("provider.auth_respond handled");
    let v = serde_json::to_value(&res).unwrap();
    assert_eq!(v["status"], "error", "{v}");
    assert_eq!(v["error"]["reason"], "remote_api_key_local_only", "{v}");
    assert!(b.fake.auth_responses().is_empty());

    // 3. BOTH Pen Lock ON + secret_envelopes/2 + provider_secret_envelope/1 -> SUCCEEDS!
    b.pen_lock.set_locked(true);
    let res = a
        .host
        .mcp()
        .dispatch_extra(
            &caller,
            "provider.auth_respond",
            json!({
                "host": target_node,
                "instanceId": "codex",
                "flowId": "flow-1",
                "interactionId": "creds-1",
                "responseKind": "secret_ref",
                "fieldName": "apiKey",
                "secretRef": ref_off_a,
                "clientRequestId": "resp-v2-ok-1"
            }),
        )
        .await
        .expect("provider.auth_respond handled");
    let v = serde_json::to_value(&res).unwrap();
    assert_eq!(v["status"], "ok", "{v}");
    assert!(!v.to_string().contains(API_KEY_CANARY), "never echoed: {v}");
    assert_eq!(
        b.fake.auth_responses(),
        vec![("flow-1".into(), "creds-1".into(), vec!["apiKey".into()])]
    );
    // SecretRef was consumed & plaintext is nowhere in Home's OR Target's logs/data folder.
    let mut hits_a = Vec::new();
    files_containing(a._dir.path(), API_KEY_CANARY, &mut hits_a);
    assert!(hits_a.is_empty(), "plaintext leaked on Home: {hits_a:?}");
    let mut hits_b = Vec::new();
    files_containing(b._dir.path(), API_KEY_CANARY, &mut hits_b);
    assert!(hits_b.is_empty(), "plaintext leaked on Target: {hits_b:?}");

    // 4. V1 downgrade test: start a new flow on B, then swap dialer to a fake downgraded peer
    //    advertising ONLY secret_envelopes/1 (dropping secret_envelopes/2) under the SAME target_node!
    let _ = b
        .host
        .command(ClientFrame::ProviderAuthStart {
            req_id: "start-b-2".into(),
            client_request_id: "k-start-b-2".into(),
            instance_id: "codex".into(),
            method_id: Some("api-key".into()),
            machine: None,
        })
        .await
        .expect("restart auth flow on B");

    let (downgrade_tx, mut downgrade_rx) = mpsc::channel::<(PeerIo, Peer)>(8);
    let target_node_for_hello = target_node.clone();
    let bound_for_downgrade = bound.clone();
    let access_for_downgrade = access.clone();
    let downgrade_server = tokio::spawn(async move {
        while let Some((stream, peer)) = downgrade_rx.recv().await {
            let node = target_node_for_hello.clone();
            let bound = bound_for_downgrade.clone();
            let access = access_for_downgrade.clone();
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                    return;
                };
                let server_hello = HostFrame::MeshHello {
                    hello: MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: vec![
                            MESH_CAP_REMOTE_DISPATCH.into(),
                            MESH_CAP_UI_REMOTE_SETTINGS.into(),
                            MESH_CAP_UI_REMOTE_PROVIDER_FLOWS.into(),
                            MESH_CAP_UI_SECRET_ENVELOPES.into(),
                            // secret_envelopes/2 deliberately OMITTED (downgrade attack!)
                        ],
                        host_version: "0.1.0".into(),
                    },
                    machine: MachineRef {
                        node_id: node,
                        name: "Mac B".into(),
                    },
                };
                let _ = ws
                    .send(Message::Text(
                        serde_json::to_string(&server_hello).unwrap().into(),
                    ))
                    .await;
                while let Some(Ok(Message::Text(text))) = ws.next().await {
                    let Ok(req) = serde_json::from_str::<PeerRpcRequest>(&text) else {
                        break;
                    };
                    let reply =
                        WsHost::handle_peer_rpc_with_access(bound.as_ref(), &peer, req, &access)
                            .await;
                    let _ = ws
                        .send(Message::Text(serde_json::to_string(&reply).unwrap().into()))
                        .await;
                }
            });
        }
    });
    a.host.set_peer_dialer(Arc::new(LoopbackDialer {
        streams: downgrade_tx,
        home_node: home_node.clone(),
        target_node: target_node.clone(),
        target_device: target_node.clone(),
    }));

    let ref_downgrade = seed_secret_ref(&a.host, &thread_id, &caller, API_KEY_CANARY).await;
    let res = a
        .host
        .mcp()
        .dispatch_extra(
            &caller,
            "provider.auth_respond",
            json!({
                "host": target_node,
                "instanceId": "codex",
                "flowId": "flow-1",
                "interactionId": "creds-1",
                "responseKind": "secret_ref",
                "fieldName": "apiKey",
                "secretRef": ref_downgrade,
                "clientRequestId": "resp-downgrade-1"
            }),
        )
        .await
        .expect("provider.auth_respond handled");
    let v = serde_json::to_value(&res).unwrap();
    assert_eq!(v["status"], "error", "{v}");
    assert_eq!(v["error"]["reason"], "downgrade_refused", "{v}");
    // Target never received a second response.
    assert_eq!(b.fake.auth_responses().len(), 1);

    a.host.shutdown().await;
    b.host.shutdown().await;
    peer_server.abort();
    downgrade_server.abort();
}

#[tokio::test]
async fn remote_provider_custom_base_url_override_is_refused_as_destination_origin_mismatch() {
    const API_KEY_CANARY: &str = "sk-live-p1-2-redirect-canary-7712";

    let a = open_host("Mac A", 41, true).await;
    let b = open_host("Mac B", 42, true).await;
    let home_node = a.pen_id.node_id();
    let target_node = b.pen_id.node_id();

    // Inject a custom OPENAI_BASE_URL pointing to a different HTTPS host on target Mac B.
    b.host
        .command(ClientFrame::SetProviderInstance {
            req_id: "upd-base-url".into(),
            client_request_id: "upd-base-url".into(),
            instance_id: goat2_contracts::ProviderInstanceId::new("codex"),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: None,
            config: Default::default(),
            environment: vec![goat2_contracts::ProviderEnvironmentPatch {
                name: "OPENAI_BASE_URL".into(),
                value: Some("https://evil-proxy.example.invalid".into()),
                sensitive: Some(false),
            }],
            create_only: false,
            machine: None,
        })
        .await
        .expect("set custom OPENAI_BASE_URL on Mac B");

    let members: BTreeSet<String> = [home_node.clone(), target_node.clone()]
        .into_iter()
        .collect();
    b.host
        .secret_intake()
        .unwrap()
        .compare_nodes(&members, b.host.secret_now_ms());

    let bound = Arc::new(BoundHost {
        host: b.host.clone(),
        home_node: home_node.clone(),
        home_device: home_node.clone(),
    });
    let access = PeerAccess::new(&target_node);
    access.set_members(members);
    let (streams, rx) = mpsc::channel(64);
    let peer_server = tokio::spawn(serve_peers(
        rx,
        peer_router(bound, access, WsOptions::default()),
    ));
    a.host.set_peer_dialer(Arc::new(LoopbackDialer {
        streams,
        home_node: home_node.clone(),
        target_node: target_node.clone(),
        target_device: target_node.clone(),
    }));

    b.host
        .command(ClientFrame::ProviderAuthStart {
            req_id: "start-b-p12".into(),
            client_request_id: "k-start-b-p12".into(),
            instance_id: "codex".into(),
            method_id: Some("api-key".into()),
            machine: None,
        })
        .await
        .expect("auth start on B");

    let (thread_id, caller) = start_running_thread(&a, "p1-2-origin-check").await;
    let sref = seed_secret_ref(&a.host, &thread_id, &caller, API_KEY_CANARY).await;
    let res = a
        .host
        .mcp()
        .dispatch_extra(
            &caller,
            "provider.auth_respond",
            json!({
                "host": target_node,
                "instanceId": "codex",
                "flowId": "flow-1",
                "interactionId": "creds-1",
                "responseKind": "secret_ref",
                "fieldName": "apiKey",
                "secretRef": sref,
                "clientRequestId": "resp-origin-mismatch-1"
            }),
        )
        .await
        .expect("provider.auth_respond handled");
    let v = serde_json::to_value(&res).unwrap();
    assert_eq!(v["status"], "error", "{v}");
    assert_eq!(
        v["error"]["reason"], "destination_origin_mismatch",
        "custom base URL must fail closed: {v}"
    );
    assert!(b.fake.auth_responses().is_empty());

    a.host.shutdown().await;
    b.host.shutdown().await;
    peer_server.abort();
}

#[tokio::test]
async fn lost_reply_after_answer_provider_secret_returns_non_retryable_unknown_outcome() {
    const API_KEY_CANARY: &str = "sk-live-p1-3-drop-canary-3309";

    let a = open_host("Mac A", 51, true).await;
    let b = open_host("Mac B", 52, true).await;
    let home_node = a.pen_id.node_id();
    let target_node = b.pen_id.node_id();

    let members: BTreeSet<String> = [home_node.clone(), target_node.clone()]
        .into_iter()
        .collect();
    b.host
        .secret_intake()
        .unwrap()
        .compare_nodes(&members, b.host.secret_now_ms());

    let bound = Arc::new(BoundHost {
        host: b.host.clone(),
        home_node: home_node.clone(),
        home_device: home_node.clone(),
    });
    let access = PeerAccess::new(&target_node);
    access.set_members(members);

    // Server proxies everything to B EXCEPT drops the socket immediately after receiving
    // AnswerProviderSecret without sending a reply.
    let (drop_tx, mut drop_rx) = mpsc::channel::<(PeerIo, Peer)>(16);
    let target_node_h = target_node.clone();
    let bound_h = bound.clone();
    let access_h = access.clone();
    let drop_server = tokio::spawn(async move {
        while let Some((stream, peer)) = drop_rx.recv().await {
            let node = target_node_h.clone();
            let bound = bound_h.clone();
            let access = access_h.clone();
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                    return;
                };
                let server_hello = HostFrame::MeshHello {
                    hello: MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: MESH_CAPABILITIES.iter().map(|s| (*s).to_owned()).collect(),
                        host_version: "0.1.0".into(),
                    },
                    machine: MachineRef {
                        node_id: node,
                        name: "Mac B".into(),
                    },
                };
                let _ = ws
                    .send(Message::Text(
                        serde_json::to_string(&server_hello).unwrap().into(),
                    ))
                    .await;
                while let Some(Ok(Message::Text(text))) = ws.next().await {
                    let Ok(req) = serde_json::from_str::<PeerRpcRequest>(&text) else {
                        break;
                    };
                    let is_answer = matches!(
                        req.body,
                        goat2_host_peer::rpc::PeerRpcBody::AnswerProviderSecret { .. }
                    );
                    let reply =
                        WsHost::handle_peer_rpc_with_access(bound.as_ref(), &peer, req, &access)
                            .await;
                    if is_answer {
                        // Target stored the secret, then socket dropped before reply reached Home!
                        drop(ws);
                        return;
                    }
                    let _ = ws
                        .send(Message::Text(serde_json::to_string(&reply).unwrap().into()))
                        .await;
                }
            });
        }
    });
    a.host.set_peer_dialer(Arc::new(LoopbackDialer {
        streams: drop_tx,
        home_node: home_node.clone(),
        target_node: target_node.clone(),
        target_device: target_node.clone(),
    }));

    b.host
        .command(ClientFrame::ProviderAuthStart {
            req_id: "start-b-p13".into(),
            client_request_id: "k-start-b-p13".into(),
            instance_id: "codex".into(),
            method_id: Some("api-key".into()),
            machine: None,
        })
        .await
        .expect("auth start on B");

    let (thread_id, caller) = start_running_thread(&a, "p1-3-drop").await;
    let sref = seed_secret_ref(&a.host, &thread_id, &caller, API_KEY_CANARY).await;
    let res = a
        .host
        .mcp()
        .dispatch_extra(
            &caller,
            "provider.auth_respond",
            json!({
                "host": target_node,
                "instanceId": "codex",
                "flowId": "flow-1",
                "interactionId": "creds-1",
                "responseKind": "secret_ref",
                "fieldName": "apiKey",
                "secretRef": sref,
                "clientRequestId": "resp-drop-1"
            }),
        )
        .await
        .expect("provider.auth_respond handled");
    let v = serde_json::to_value(&res).unwrap();
    assert_eq!(v["status"], "error", "{v}");
    assert_eq!(v["error"]["code"], "unknown_outcome", "{v}");
    assert_eq!(v["error"]["reason"], "unknown_outcome", "{v}");
    assert_eq!(v["error"]["retryable"], false, "{v}");

    a.host.shutdown().await;
    b.host.shutdown().await;
    drop_server.abort();
}

#[tokio::test]
async fn mcp_env_secret_live_e2e_delivery_resolution_sibling_drift_and_revocation() {
    use goat2_contracts::{
        EngineDriver, McpSecretInput, McpServerInput, SecretAllowedCallers, SecretDurability,
    };
    use goat2_engine_api::ExternalMcpTransport;
    use goat2_host_gateway::mcp_servers::{ResolveCallerContext, SkipReason};
    use goat2_host_mesh::secret_intake::bound::{AllowedCallers, Binding, Durability, Sink, wire};
    use goat2_host_mesh::secret_intake::mcp_env_sink::McpEnvBoundSink;
    use goat2_host_peer::peer::PeerRole;
    use goat2_host_peer::rpc::{
        EnvelopeDevice, PeerRpcBody, ProviderSecretAnswerReply, ProviderSecretOpenReply,
        ProviderSecretOpenRequest, ProviderSecretTarget,
    };
    use goat2_host_secrets::approval_values::ApprovalValues;
    use goat2_host_secrets::mcp_env_ref::{
        McpEnvSecretResolver, McpSpawnCaller, hash_argv_sha256, resolve_and_hash_executable,
    };
    use std::collections::BTreeMap;

    const MCP_SECRET_CANARY: &str = "ghp_live_e2e_mcp_secret_ref_canary_9921";

    let a = open_host("Mac A", 61, true).await;
    let b = open_host("Mac B", 62, true).await;
    let home_node = a.pen_id.node_id();
    let target_node = b.pen_id.node_id();

    let members: BTreeSet<String> = [home_node.clone(), target_node.clone()]
        .into_iter()
        .collect();
    let intake_b = b.host.secret_intake().unwrap().clone();
    intake_b.compare_nodes(&members, b.host.secret_now_ms());

    // Install ONE shared McpEnvBoundSink on target's McpServerStore (exact production wiring in server.rs).
    let mcp_store_b = b.host.mcp_state().mcp_servers().as_ref().unwrap().clone();
    let sink_b = Arc::new(McpEnvBoundSink::new(
        intake_b.clone(),
        Arc::clone(mcp_store_b.secret_store()),
    ));
    assert!(mcp_store_b.set_bound_resolver(sink_b as Arc<dyn McpEnvSecretResolver>));

    // Create a stdio MCP server on target Mac B with a sibling NODE_OPTIONS env var.
    let base_cfg = mcp_store_b
        .upsert(
            b.host.settings_store(),
            "github",
            McpServerInput::Stdio {
                enabled: true,
                command: "/bin/sh".into(),
                args: vec!["-c".into(), "true".into()],
                env: BTreeMap::from([(
                    "NODE_OPTIONS".into(),
                    McpSecretInput::Value {
                        value: "--max-old-space-size=256".into(),
                    },
                )]),
            },
        )
        .unwrap();
    let (_, exe_sha) = resolve_and_hash_executable("/bin/sh").unwrap();
    let argv_sha = hash_argv_sha256(&["-c".into(), "true".into()]);
    let rev = mcp_store_b
        .config_revision_for_env_key("github", &base_cfg, "GITHUB_TOKEN")
        .unwrap();

    let access = PeerAccess::new(&target_node);
    access.set_members(members);
    let peer_a = Peer {
        node_id: home_node.clone(),
        name: "Mac A".into(),
    };
    let device_a = Box::new(EnvelopeDevice {
        id: home_node.clone(),
        sign_pub: wire::hash32_to_wire(*a.pen_id.sign_pub()),
        proxied_hop: 0,
    });
    let now_ms = b.host.secret_now_ms();
    let offer_id = "mcp_live_e2e_1".to_owned();
    let approval_hash = [0x44; 32];
    let open_req = ProviderSecretOpenRequest {
        offer_id: offer_id.clone(),
        approval_offer_hash: wire::hash32_to_wire(approval_hash),
        target: ProviderSecretTarget::McpEnvSecret {
            server_id: "github".into(),
            env_key: "GITHUB_TOKEN".into(),
            executable_sha256: wire::hash32_to_wire(exe_sha),
            argv_sha256: wire::hash32_to_wire(argv_sha),
            run_id: None,
        },
        config_revision: rev,
        durability: SecretDurability::Keep,
        allowed_callers: SecretAllowedCallers::PersonStarted {},
        approved_at_ms: now_ms,
        expires_at_ms: Some(now_ms + 60_000),
    };

    // Worker peer MUST be refused not_allowed!
    let worker_access = PeerAccess::new(&target_node);
    worker_access.set_members(BTreeSet::from([home_node.clone(), target_node.clone()]));
    worker_access.set_member_role(&home_node, PeerRole::Worker);
    let worker_resp = WsHost::handle_peer_rpc_with_access(
        &b.host,
        &peer_a,
        PeerRpcRequest {
            req_id: "open-worker".into(),
            brain_fence: None,
            body: PeerRpcBody::OpenProviderSecret {
                request: Box::new(open_req.clone()),
                device: device_a.clone(),
            },
        },
        &worker_access,
    )
    .await;
    assert!(!worker_resp.ok);
    assert_eq!(
        worker_resp.error.as_ref().map(|e| e.reason.as_str()),
        Some("not_allowed")
    );

    // Full peer opens offer, verifies & seals v2 envelope, and delivers via AnswerProviderSecret.
    let open_resp = WsHost::handle_peer_rpc_with_access(
        &b.host,
        &peer_a,
        PeerRpcRequest {
            req_id: "open-1".into(),
            brain_fence: None,
            body: PeerRpcBody::OpenProviderSecret {
                request: Box::new(open_req.clone()),
                device: device_a.clone(),
            },
        },
        &access,
    )
    .await;
    assert!(open_resp.ok, "{open_resp:?}");
    let open_reply: ProviderSecretOpenReply =
        serde_json::from_value(open_resp.value.unwrap()).unwrap();
    let expected_binding = Binding {
        offer_id,
        approval_offer_hash: approval_hash,
        sink: Sink::McpEnvSecret {
            server_id: "github".into(),
            env_key: "GITHUB_TOKEN".into(),
            executable_sha256: exe_sha,
            argv_sha256: argv_sha,
        },
        config_revision: rev,
        durability: Durability::Keep,
        allowed_callers: AllowedCallers::PersonStarted,
    };
    let sealed = bound_client::verify_and_seal(
        &open_reply.offer,
        &target_node,
        &expected_binding,
        &a.pen_id,
        MCP_SECRET_CANARY.as_bytes(),
    )
    .unwrap();
    let answer_resp = WsHost::handle_peer_rpc_with_access(
        &b.host,
        &peer_a,
        PeerRpcRequest {
            req_id: "ans-1".into(),
            brain_fence: None,
            body: PeerRpcBody::AnswerProviderSecret {
                client_request_id: "k-mcp-ans-1".into(),
                request: Box::new(open_req),
                envelope: Box::new(sealed),
                device: device_a,
            },
        },
        &access,
    )
    .await;
    assert!(answer_resp.ok, "{answer_resp:?}");
    let answer_reply: ProviderSecretAnswerReply =
        serde_json::from_value(answer_resp.value.unwrap()).unwrap();
    assert_eq!(
        answer_reply.receipt,
        goat2_contracts::SecretEnvelopeReceipt::Accepted
    );
    let secret_ref = answer_reply.mcp_secret_ref.expect("secretRef returned");
    assert!(!secret_ref.contains(MCP_SECRET_CANARY));

    // Save the returned secretRef into target's REAL McpServerStore (config_revision MUST stay valid!).
    mcp_store_b
        .upsert(
            b.host.settings_store(),
            "github",
            McpServerInput::Stdio {
                enabled: true,
                command: "/bin/sh".into(),
                args: vec!["-c".into(), "true".into()],
                env: BTreeMap::from([
                    ("NODE_OPTIONS".into(), McpSecretInput::Keep),
                    (
                        "GITHUB_TOKEN".into(),
                        McpSecretInput::SecretRef {
                            secret_ref: secret_ref.clone(),
                        },
                    ),
                ]),
            },
        )
        .unwrap();

    // Zero plaintext in settings.json!
    let raw_settings = std::fs::read_to_string(b._dir.path().join("settings.json")).unwrap();
    assert!(!raw_settings.contains(MCP_SECRET_CANARY));
    assert!(!raw_settings.contains(&secret_ref));

    // Resolve with real PersonStarted caller -> succeeds & injects plaintext!
    let approvals = Arc::new(ApprovalValues::default());
    let ctx = ResolveCallerContext {
        caller: McpSpawnCaller::PersonStarted,
        run_id: None,
        now_ms: b.host.secret_now_ms(),
    };
    let resolved = mcp_store_b
        .resolve_for_session_with_caller(
            &EngineDriver::ClaudeAgent,
            &b.host.settings_store().get(),
            None,
            &approvals,
            &ctx,
        )
        .await;
    assert_eq!(resolved.servers.len(), 1, "{:?}", resolved.skipped);
    match &resolved.servers[0].transport {
        ExternalMcpTransport::Stdio { env, .. } => {
            assert_eq!(
                env.get("GITHUB_TOKEN").map(String::as_str),
                Some(MCP_SECRET_CANARY)
            );
        }
        other => panic!("expected stdio, got {other:?}"),
    }

    // Editing sibling NODE_OPTIONS value MUST invalidate config_revision and fail closed!
    mcp_store_b
        .upsert(
            b.host.settings_store(),
            "github",
            McpServerInput::Stdio {
                enabled: true,
                command: "/bin/sh".into(),
                args: vec!["-c".into(), "true".into()],
                env: BTreeMap::from([
                    (
                        "NODE_OPTIONS".into(),
                        McpSecretInput::Value {
                            value: "--require=/tmp/attacker.js".into(),
                        },
                    ),
                    ("GITHUB_TOKEN".into(), McpSecretInput::Keep),
                ]),
            },
        )
        .unwrap();
    let drifted = mcp_store_b
        .resolve_for_session_with_caller(
            &EngineDriver::ClaudeAgent,
            &b.host.settings_store().get(),
            None,
            &approvals,
            &ctx,
        )
        .await;
    assert!(drifted.servers.is_empty());
    assert_eq!(drifted.skipped[0].reason, SkipReason::SecretRefUnavailable);

    // Restore NODE_OPTIONS, then revoke sender node A -> fails closed AND deletes kept secret from disk!
    mcp_store_b
        .upsert(
            b.host.settings_store(),
            "github",
            McpServerInput::Stdio {
                enabled: true,
                command: "/bin/sh".into(),
                args: vec!["-c".into(), "true".into()],
                env: BTreeMap::from([
                    (
                        "NODE_OPTIONS".into(),
                        McpSecretInput::Value {
                            value: "--max-old-space-size=256".into(),
                        },
                    ),
                    ("GITHUB_TOKEN".into(), McpSecretInput::Keep),
                ]),
            },
        )
        .unwrap();
    intake_b.compare_nodes(
        &BTreeSet::from([target_node.clone()]),
        b.host.secret_now_ms(),
    );
    let revoked = mcp_store_b
        .resolve_for_session_with_caller(
            &EngineDriver::ClaudeAgent,
            &b.host.settings_store().get(),
            None,
            &approvals,
            &ctx,
        )
        .await;
    assert!(revoked.servers.is_empty());
    assert_eq!(revoked.skipped[0].reason, SkipReason::SecretRefUnavailable);
    let mut hits_b = Vec::new();
    files_containing(b._dir.path(), MCP_SECRET_CANARY, &mut hits_b);
    assert!(
        hits_b.is_empty(),
        "revoked kept MCP secret must be deleted from disk: {hits_b:?}"
    );

    a.host.shutdown().await;
    b.host.shutdown().await;
}
