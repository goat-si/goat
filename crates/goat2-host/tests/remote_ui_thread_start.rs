//! Deterministic loopback integration tests for Bridge #2:
//! Remote Thread Dispatch over Pen 2 (`ws/peer.rs` `/mesh/rpc`).
//!
//! Two real `goat2-host` `Host` instances (`peer-a` and `peer-b`) are connected bidirectionally
//! through their real `ws::peer::peer_router` + `serve_peers` + `PeerAccess` + `MeshHello` stack
//! over in-memory duplex streams, exercising the entire Pen 2 peer RPC transport, scope
//! authorization, `<remote_reports>` prompt-injection framing, and completion wakes.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, MachineRef, ModelSelection, RuntimeMode, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::mcp::remote_dispatch::{OpenedPeerStream, PeerDialer, RemoteDialError};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{Peer, PeerAccess, PeerIo, peer_io, peer_router, serve_peers};
use tokio::sync::mpsc;

struct PeerNodeHarness {
    _dir: tempfile::TempDir,
    host: Host,
    _fake: FakeEngine,
    _access: Arc<PeerAccess>,
    streams: mpsc::Sender<(PeerIo, Peer)>,
    _server: tokio::task::JoinHandle<()>,
}

/// Delivers an accepted peer stream (and the proved caller) to one in-process peer router.
type PeerAccept = mpsc::Sender<(PeerIo, Peer)>;

/// Loopback dialer that connects a caller peer to target peers' real `ws::peer::peer_router`.
struct LoopbackMeshDialer {
    caller: Peer,
    peers: Mutex<HashMap<String, (String, PeerAccept)>>,
}

struct PausedDialer {
    inner: Arc<LoopbackMeshDialer>,
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

struct LegacyDialer {
    sent: Arc<std::sync::atomic::AtomicBool>,
    supports_ui_start: bool,
}

#[async_trait]
impl PeerDialer for LegacyDialer {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        Some(device_id.to_owned())
    }
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (client, server) = tokio::io::duplex(65536);
        let device = host.to_owned();
        let sent = self.sent.clone();
        let supports_ui_start = self.supports_ui_start;
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = goat2_contracts::HostFrame::MeshHello {
                hello: goat2_contracts::MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: if supports_ui_start {
                        vec!["remote_dispatch/1".into(), "ui_start_thread/1".into()]
                    } else {
                        vec!["remote_dispatch/1".into()]
                    },
                    host_version: "old".into(),
                },
                machine: MachineRef {
                    node_id: device,
                    name: "old".into(),
                },
            };
            ws.send(tokio_tungstenite::tungstenite::Message::Text(
                serde_json::to_string(&hello).unwrap().into(),
            ))
            .await
            .unwrap();
            if matches!(
                ws.next().await,
                Some(Ok(tokio_tungstenite::tungstenite::Message::Text(_)))
            ) {
                sent.store(true, std::sync::atomic::Ordering::SeqCst);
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

#[async_trait]
impl PeerDialer for PausedDialer {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        self.inner.resolve_ui_device(device_id)
    }
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        self.started.notify_one();
        self.release.notified().await;
        self.inner.open_rpc_stream(host).await
    }
}

impl LoopbackMeshDialer {
    fn new(caller_id: &str, caller_name: &str) -> Arc<Self> {
        Arc::new(Self {
            caller: Peer {
                node_id: caller_id.to_owned(),
                name: caller_name.to_owned(),
            },
            peers: Mutex::new(HashMap::new()),
        })
    }

    fn register(&self, alias: &str, node_id: &str, streams: mpsc::Sender<(PeerIo, Peer)>) {
        self.peers
            .lock()
            .unwrap()
            .insert(alias.to_owned(), (node_id.to_owned(), streams));
    }
}

#[async_trait]
impl PeerDialer for LoopbackMeshDialer {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        self.peers
            .lock()
            .unwrap()
            .get(device_id)
            .map(|(node, _)| node.clone())
    }
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (peer_node_id, tx) = {
            let map = self.peers.lock().unwrap();
            map.get(host)
                .cloned()
                .ok_or_else(|| RemoteDialError::UnknownPeer(host.to_owned()))?
        };
        let (client, server) = tokio::io::duplex(1 << 16);
        tx.send((peer_io(Vec::new(), server), self.caller.clone()))
            .await
            .map_err(|_| RemoteDialError::Unreachable(format!("peer '{host}' closed")))?;
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: peer_node_id.clone(),
            peer_name: host.to_owned(),
            expect_device: None,
        })
    }
}

async fn make_peer(node_id: &str, members: &[&str], script: FakeScript) -> PeerNodeHarness {
    make_peer_with_machine(node_id, members, script, true).await
}

async fn make_peer_with_machine(
    node_id: &str,
    members: &[&str],
    script: FakeScript,
    expose_machine: bool,
) -> PeerNodeHarness {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into());
    opts.memory_sample = Duration::from_secs(3600);
    opts.child_coalesce = Duration::from_millis(10);
    opts.collect_window = Duration::from_millis(10);
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(script);
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    let machine: MachineRef =
        serde_json::from_value(serde_json::json!({"nodeId": node_id, "name": node_id})).unwrap();
    if expose_machine {
        host.set_machine(machine);
    }
    host.start(&[]).await.unwrap();

    let access = PeerAccess::new(node_id);
    access.set_members(
        members
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<BTreeSet<_>>(),
    );
    let (streams, rx) = mpsc::channel(32);
    let router = peer_router(Arc::new(host.clone()), access.clone(), WsOptions::default());
    let server = tokio::spawn(serve_peers(rx, router));

    PeerNodeHarness {
        _dir: dir,
        host,
        _fake: fake,
        _access: access,
        streams,
        _server: server,
    }
}

#[tokio::test]
async fn remote_ui_start_creates_thread_on_peer() {
    let peer_a = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    let peer_b = make_peer("peer-b", &["peer-a"], FakeScript::default()).await;
    let before = peer_b.host.store().cards().len();
    let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer.register("peer-b", "peer-b", peer_b.streams.clone());
    peer_a.host.set_peer_dialer(dialer);
    let result = peer_a
        .host
        .command(start("peer-b", "ui-start", "hello"))
        .await
        .expect("remote start succeeds");
    let id = result.thread_id.expect("thread id");
    let card = peer_b.host.store().card(&id).unwrap();
    assert!(card.launched_by.is_none());
    assert_eq!(peer_b.host.store().cards().len(), before + 1);
    let lines = peer_b.host.store().read_after(&id, 0).unwrap();
    let input = lines
        .iter()
        .find_map(|line| match &line.event {
            goat2_contracts::LogEvent::InputAccepted(input) => Some(input),
            _ => None,
        })
        .expect("first input recorded");
    assert_eq!(input.from, goat2_contracts::InputSource::User);
    assert_eq!(input.text, "hello");
    assert!(input.created_by.is_none());
    assert!(input.sender_thread_id.is_none());
    assert!(input.creation_source.is_none());
    assert_eq!(input.client_request_id, "peer-a:ui:ui-start");
}

#[tokio::test]
async fn remote_start_in_a_project_the_peer_lost_names_the_machine() {
    let peer_a = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    let peer_b = make_peer("peer-b", &["peer-a"], FakeScript::default()).await;
    let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer.register("peer-b", "peer-b", peer_b.streams.clone());
    peer_a.host.set_peer_dialer(dialer);
    let mut frame = start("peer-b", "lost-project", "hello");
    if let ClientFrame::StartThread { project_id, .. } = &mut frame {
        *project_id = Some(serde_json::from_value(serde_json::json!("project-gone")).unwrap());
    }
    let error = peer_a.host.command(frame).await.unwrap_err();
    assert_eq!(error.reason, "project_not_found");
    assert!(
        error.message.contains("no longer has that project"),
        "{}",
        error.message
    );
    assert!(!error.message.contains("project-gone"), "{}", error.message);
}

#[tokio::test]
async fn remote_ui_plan_is_preserved_and_unsupported_provider_is_refused() {
    use goat2_contracts::{
        ProviderInteractionMode, ProviderProbeResult, ServerProviderAuth, ServerProviderAuthStatus,
        ServerProviderState,
    };
    let a = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    let b = make_peer("peer-b", &["peer-a"], FakeScript::default()).await;
    b._fake.set_supports_plan_mode(true);
    b._fake.set_probe(Ok(ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed: true,
        version: Some("1.0.0".into()),
        installed_version: None,
        cli: None,
        binary_path: None,
        status: ServerProviderState::Ready,
        auth: ServerProviderAuth {
            status: ServerProviderAuthStatus::Authenticated,
            auth_type: None,
            label: None,
            email: None,
            action: None,
            can_logout: None,
            subscription_sharing: None,
            profile_id: None,
            workspace_id: None,
            endpoint: None,
        },
        models: vec![],
        checked_at: "2026-12-01T00:00:00Z".into(),
        message: None,
    }));
    b.host
        .command(ClientFrame::RefreshProviders {
            req_id: "probe".into(),
            client_request_id: "probe-plan-ui".into(),
            instance_id: None,
            refresh_models: Some(true),
            cwd: None,
        })
        .await
        .unwrap();
    let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer.register("peer-b", "peer-b", b.streams.clone());
    a.host.set_peer_dialer(dialer);
    let mut request = start("peer-b", "plan-ui", "hello");
    if let ClientFrame::StartThread {
        interaction_mode, ..
    } = &mut request
    {
        *interaction_mode = Some(ProviderInteractionMode::Plan);
    }
    let id = a.host.command(request).await.unwrap().thread_id.unwrap();
    assert_eq!(
        b.host.store().card(&id).unwrap().engine.interaction_mode,
        Some(ProviderInteractionMode::Plan)
    );
    b._fake.set_supports_plan_mode(false);
    let mut request = start("peer-b", "unsupported-plan-ui", "hello");
    if let ClientFrame::StartThread {
        interaction_mode, ..
    } = &mut request
    {
        *interaction_mode = Some(ProviderInteractionMode::Plan);
    }
    let err = a.host.command(request).await.unwrap_err();
    assert_eq!(err.reason, "not_allowed");
    assert!(!err.message.is_empty());
}

#[tokio::test]
async fn remote_ui_plan_refuses_peer_without_ui_interaction_capability() {
    let a = make_peer("peer-a", &[], FakeScript::default()).await;
    let sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
    a.host.set_peer_dialer(Arc::new(LegacyDialer {
        sent: sent.clone(),
        supports_ui_start: true,
    }));
    let mut request = start("peer-b", "legacy-plan", "hello");
    if let ClientFrame::StartThread {
        interaction_mode, ..
    } = &mut request
    {
        *interaction_mode = Some(goat2_contracts::ProviderInteractionMode::Plan);
    }
    let err = a.host.command(request).await.unwrap_err();
    assert_eq!(err.reason, "not_allowed");
    assert!(err.message.contains("interaction mode"));
    assert!(!sent.load(std::sync::atomic::Ordering::SeqCst));
}

fn start(target: &str, key: &str, text: &str) -> ClientFrame {
    ClientFrame::StartThread {
        interaction_mode: None,
        attachments: None,
        context_records: None,
        machine: Some(MachineRef {
            node_id: target.into(),
            name: target.into(),
        }),
        req_id: "request".into(),
        client_request_id: key.into(),
        kind: ThreadKind::User,
        title: None,
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6.1-terra".into(),
            options: None,
        }),
        runtime_mode: Some(RuntimeMode::FullAccess),
        cwd: None,
        text: Some(text.into()),
        mode: None,
        workspace_strategy: None,
        project_id: None,
    }
}

fn options(target: &str) -> ClientFrame {
    ClientFrame::GetMachineNewThreadOptions {
        req_id: "request".into(),
        client_request_id: format!("options-{target}"),
        machine: MachineRef {
            node_id: target.into(),
            name: format!("Machine {target}"),
        },
    }
}

#[tokio::test]
async fn remote_options_return_peer_projects_and_enabled_providers() {
    let a = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    let b = make_peer("peer-b", &["peer-a"], FakeScript::default()).await;
    let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer.register("peer-b", "peer-b", b.streams.clone());
    a.host.set_peer_dialer(dialer);
    assert!(
        a.host
            .command(options("peer-b"))
            .await
            .unwrap()
            .machine_new_thread_options
            .unwrap()
            .projects
            .is_empty()
    );
    let repo = b._dir.path().join("repo");
    let plain = b._dir.path().join("plain");
    std::fs::create_dir(&repo).unwrap();
    std::fs::create_dir(&plain).unwrap();
    assert!(
        std::process::Command::new("git")
            .arg("init")
            .arg("-q")
            .arg(&repo)
            .status()
            .unwrap()
            .success()
    );
    let mut ids = Vec::new();
    for (title, path) in [("repo", &repo), ("plain", &plain)] {
        let value = b
            .host
            .command(ClientFrame::CreateProject {
                req_id: title.into(),
                client_request_id: title.into(),
                title: goat2_contracts::ProjectText::parse(title).unwrap(),
                workspace_root: Some(
                    goat2_contracts::ProjectText::parse(&path.to_string_lossy()).unwrap(),
                ),
                create_workspace_root_if_missing: None,
                default_model_selection: None,
                scripts: None,
            })
            .await
            .unwrap();
        ids.push(value.project_created.unwrap().project.id);
    }
    let result = a.host.command(options("peer-b")).await.expect("options");
    let actual = result.machine_new_thread_options.expect("options value");
    assert_eq!(
        actual.projects,
        b.host.watch_projects().unwrap().borrow().clone()
    );
    assert_eq!(actual.worktree_project_ids, vec![ids[0].clone()]);
    let expected = b
        .host
        .watch_providers()
        .borrow()
        .clone()
        .expect("providers loaded");
    assert_eq!(
        actual.providers,
        expected
            .into_iter()
            .filter(|p| p.enabled)
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn remote_options_refuse_unknown_device_and_older_peer() {
    let a = make_peer("peer-a", &[], FakeScript::default()).await;
    a.host
        .set_peer_dialer(LoopbackMeshDialer::new("peer-a", "peer-a"));
    let err = a.host.command(options("missing")).await.unwrap_err();
    assert_eq!(err.reason, "not_available");
    assert!(err.message.contains("Machine missing"));
    let sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
    a.host.set_peer_dialer(Arc::new(LegacyDialer {
        sent: sent.clone(),
        supports_ui_start: false,
    }));
    let err = a.host.command(options("peer-b")).await.unwrap_err();
    assert_eq!(err.reason, "not_available");
    assert!(err.message.contains("Machine peer-b") && err.message.contains("older"));
    assert!(!sent.load(std::sync::atomic::Ordering::SeqCst));
}

#[tokio::test]
async fn retry_reuses_thread_and_rejects_changed_payload() {
    let a = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    let b = make_peer("peer-b", &["peer-a"], FakeScript::default()).await;
    let before = b.host.store().cards().len();
    let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer.register("peer-b", "peer-b", b.streams.clone());
    a.host.set_peer_dialer(dialer);
    let first = a
        .host
        .command(start("peer-b", "same", "hello"))
        .await
        .unwrap();
    let second = a
        .host
        .command(start("peer-b", "same", "hello"))
        .await
        .unwrap();
    assert_eq!(first.thread_id, second.thread_id);
    assert_eq!(b.host.store().cards().len(), before + 1);
    let err = a
        .host
        .command(start("peer-b", "same", "different"))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "idempotency_conflict");
}

#[tokio::test]
async fn retry_from_new_origin_replays_receiver_receipt() {
    let a = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    let b = make_peer("peer-b", &["peer-a"], FakeScript::default()).await;
    let before = b.host.store().cards().len();
    let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer.register("peer-b", "peer-b", b.streams.clone());
    a.host.set_peer_dialer(dialer.clone());
    let first = a
        .host
        .command(start("peer-b", "receipt", "hello"))
        .await
        .unwrap();
    let restarted = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    restarted.host.set_peer_dialer(dialer);
    let second = restarted
        .host
        .command(start("peer-b", "receipt", "hello"))
        .await
        .unwrap();
    assert_eq!(first.thread_id, second.thread_id);
    assert_eq!(b.host.store().cards().len(), before + 1);
    let err = restarted
        .host
        .command(start("peer-b", "receipt", "changed"))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "idempotency_conflict");
}

#[tokio::test]
async fn local_target_uses_local_start() {
    let a = make_peer("peer-a", &[], FakeScript::default()).await;
    let value = a
        .host
        .command(start("peer-a", "local", "hello"))
        .await
        .unwrap();
    assert!(a.host.store().card(&value.thread_id.unwrap()).is_some());
}

#[tokio::test]
async fn local_target_uses_persisted_identity_before_machine_publication() {
    let a = make_peer_with_machine("unused", &[], FakeScript::default(), false).await;
    let id =
        std::fs::read_to_string(a._dir.path().join(goat2_fleet::identity::DEVICE_ID_FILE)).unwrap();
    let id = id.trim();
    let value = a
        .host
        .command(start(id, "local-startup", "hello"))
        .await
        .unwrap();
    assert!(a.host.store().card(&value.thread_id.unwrap()).is_some());
}

#[tokio::test]
async fn offline_and_wrong_device_fail_before_launch() {
    let a = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    let b = make_peer("wrong-device", &["peer-a"], FakeScript::default()).await;
    let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer.register("peer-b", "peer-b", b.streams.clone());
    a.host.set_peer_dialer(dialer);
    assert_eq!(
        a.host
            .command(start("missing", "missing", "hello"))
            .await
            .unwrap_err()
            .reason,
        "not_available"
    );
    assert_eq!(
        a.host
            .command(start("peer-b", "mismatch", "hello"))
            .await
            .unwrap_err()
            .reason,
        "not_available"
    );
}

#[tokio::test]
async fn unsupported_options_fail_before_dial() {
    let a = make_peer("peer-a", &[], FakeScript::default()).await;
    let mut frame = start("peer-b", "unsupported", "hello");
    if let ClientFrame::StartThread { kind, .. } = &mut frame {
        *kind = ThreadKind::Worker;
    }
    assert_eq!(
        a.host.command(frame).await.unwrap_err().reason,
        "invalid_request"
    );
}

#[tokio::test]
async fn legacy_peer_is_refused_before_operation_is_sent() {
    let a = make_peer("peer-a", &[], FakeScript::default()).await;
    let sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
    a.host.set_peer_dialer(Arc::new(LegacyDialer {
        sent: sent.clone(),
        supports_ui_start: false,
    }));
    assert_eq!(
        a.host
            .command(start("peer-b", "legacy", "hello"))
            .await
            .unwrap_err()
            .reason,
        "not_available"
    );
    assert!(!sent.load(std::sync::atomic::Ordering::SeqCst));
}

#[tokio::test]
async fn receiver_cordon_refuses_and_retry_succeeds_after_uncordon() {
    let a = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    let b = make_peer("peer-b", &["peer-a"], FakeScript::default()).await;
    goat2_host::control::machine::cordon_machine(&b.host, "peer-b");
    let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer.register("peer-b", "peer-b", b.streams.clone());
    a.host.set_peer_dialer(dialer);
    assert_eq!(
        a.host
            .command(start("peer-b", "cordon", "hello"))
            .await
            .unwrap_err()
            .reason,
        "not_available"
    );
    goat2_host::control::machine::uncordon_machine(&b.host, "peer-b");
    assert!(
        a.host
            .command(start("peer-b", "cordon", "hello"))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn failed_reservation_persistence_refuses_without_starting() {
    let a = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    let b = make_peer("peer-b", &["peer-a"], FakeScript::default()).await;
    std::fs::write(b._dir.path().join("remote-dispatch"), b"not a directory").unwrap();
    let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer.register("peer-b", "peer-b", b.streams.clone());
    a.host.set_peer_dialer(dialer);
    assert_eq!(
        a.host
            .command(start("peer-b", "storage", "hello"))
            .await
            .unwrap_err()
            .reason,
        "not_available"
    );
}

#[tokio::test]
async fn remote_dial_does_not_hold_command_lock_and_cancel_retry_recontacts() {
    let a = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    let b = make_peer("peer-b", &["peer-a"], FakeScript::default()).await;
    let inner = LoopbackMeshDialer::new("peer-a", "peer-a");
    inner.register("peer-b", "peer-b", b.streams.clone());
    let dialer = Arc::new(PausedDialer {
        inner: inner.clone(),
        started: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    a.host.set_peer_dialer(dialer.clone());
    let host = a.host.clone();
    let task = tokio::spawn(async move { host.command(start("peer-b", "paused", "hello")).await });
    tokio::time::timeout(Duration::from_secs(5), dialer.started.notified())
        .await
        .unwrap();
    let local = tokio::time::timeout(
        Duration::from_secs(5),
        a.host.command(start("peer-a", "other", "local")),
    )
    .await
    .unwrap();
    assert!(local.is_ok());
    task.abort();
    let _ = task.await;
    let changed = a
        .host
        .command(start("peer-b", "paused", "changed"))
        .await
        .unwrap_err();
    assert_eq!(changed.reason, "idempotency_conflict");
    a.host.set_peer_dialer(inner);
    assert!(
        a.host
            .command(start("peer-b", "paused", "hello"))
            .await
            .is_ok()
    );
}
