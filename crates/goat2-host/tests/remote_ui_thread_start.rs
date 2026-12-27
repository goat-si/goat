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
    dialed: Mutex<Vec<String>>,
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
            dialed: Mutex::new(Vec::new()),
        })
    }

    fn dialed_hosts(&self) -> Vec<String> {
        self.dialed.lock().unwrap().clone()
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
        self.dialed.lock().unwrap().push(host.to_owned());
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
    make_peer_at(
        tempfile::tempdir().unwrap(),
        node_id,
        members,
        script,
        expose_machine,
    )
    .await
}

/// A peer on `dir` (a restart reopens the same data dir).
async fn make_peer_at(
    dir: tempfile::TempDir,
    node_id: &str,
    members: &[&str],
    script: FakeScript,
    expose_machine: bool,
) -> PeerNodeHarness {
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
        .with_ws_remote(std::sync::Arc::new(goat2_host_ws::WsRemoteDispatch));
    opts.plan_mode_enabled = true; // Plan coverage behind the host switch (off by default, owner 2026-12-05)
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
        auth: ServerProviderAuth::with_status(ServerProviderAuthStatus::Authenticated),
        provider_sources: None,
        models: vec![],
        catalog_freshness: None,
        catalog_fetched_at: None,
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
            machine: None,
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

/// A legacy Plan option with no interactionMode still needs a peer that keeps the mode on a start.
#[tokio::test]
async fn remote_ui_legacy_plan_option_refuses_peer_without_ui_interaction_capability() {
    let a = make_peer("peer-a", &[], FakeScript::default()).await;
    let sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
    a.host.set_peer_dialer(Arc::new(LegacyDialer {
        sent: sent.clone(),
        supports_ui_start: true,
    }));
    let mut request = start("peer-b", "legacy-plan-option", "hello");
    if let ClientFrame::StartThread {
        model_selection: Some(selection),
        ..
    } = &mut request
    {
        selection.options = Some(vec![goat2_contracts::ProviderOptionSelection {
            id: "mode".into(),
            value: goat2_contracts::ProviderOptionSelectionValue::Text("plan-mode".into()),
        }]);
    }
    let err = a.host.command(request).await.unwrap_err();
    assert_eq!(err.reason, "not_allowed");
    assert!(err.message.contains("interaction mode"), "{}", err.message);
    assert!(!sent.load(std::sync::atomic::Ordering::SeqCst));
}

fn start(target: &str, key: &str, text: &str) -> ClientFrame {
    ClientFrame::StartThread {
        additional_workspace_roots: None,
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
        goat2_host_testkit::git()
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
                machine: None,
            })
            .await
            .unwrap();
        ids.push(value.project_created.unwrap().project.id);
    }
    let result = a.host.command(options("peer-b")).await.expect("options");
    let actual = result.machine_new_thread_options.expect("options value");
    assert_eq!(serde_json::to_value(&actual).unwrap()["prTemplates"], true);
    assert_eq!(
        serde_json::to_value(&actual).unwrap()["repositoryParent"],
        true
    );
    assert_eq!(serde_json::to_value(&actual).unwrap()["createPrFork"], true);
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

fn init_test_repo(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    let run = |args: &[&str]| {
        let status = goat2_host_testkit::git()
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", dir.join(".no-global"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_DIR")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    run(&["init", "-q", "-b", "main"]);
    run(&[
        "-c",
        "user.name=T",
        "-c",
        "user.email=t@goat.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--allow-empty",
        "-q",
        "-m",
        "init",
    ]);
    // Set up origin refs + origin/HEAD -> main, then check out a feature branch so default != current.
    run(&[
        "remote",
        "add",
        "origin",
        "https://example.invalid/repo.git",
    ]);
    run(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    run(&["update-ref", "refs/remotes/origin/release/v2", "HEAD"]);
    run(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    run(&["checkout", "-q", "-b", "feature/remote-ui"]);
}

async fn bind_ws(host: Host) -> (String, tokio::task::JoinHandle<()>) {
    let app = goat2_host::ws::router(Arc::new(host));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (
        format!("ws://127.0.0.1:{}/ws?token=ui-token", addr.port()),
        server,
    )
}

async fn send_and_read_ws(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    frame: serde_json::Value,
) -> serde_json::Value {
    let expected_req_id = frame["reqId"].as_str().map(str::to_owned);
    ws.send(tokio_tungstenite::tungstenite::Message::Text(
        frame.to_string().into(),
    ))
    .await
    .unwrap();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let tokio_tungstenite::tungstenite::Message::Text(text) = msg {
            let value: serde_json::Value = serde_json::from_str(&text).unwrap();
            if (value["type"] == "command_result" || value["type"] == "error")
                && (expected_req_id.is_none()
                    || value["reqId"].as_str() == expected_req_id.as_deref())
            {
                return value;
            }
        }
    }
}

#[tokio::test]
async fn remote_list_refs_over_ws_and_two_hosts_returns_peer_branches() {
    let a = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    let b = make_peer("peer-b", &["peer-a"], FakeScript::default()).await;
    let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer.register("peer-b", "peer-b", b.streams.clone());
    a.host.set_peer_dialer(dialer.clone());

    let remote_repo = b._dir.path().join("remote-repo");
    init_test_repo(&remote_repo);
    let remote_plain = b._dir.path().join("plain");
    std::fs::create_dir(&remote_plain).unwrap();
    for (title, path) in [
        ("remote-repo", &remote_repo),
        ("remote-plain", &remote_plain),
    ] {
        b.host
            .command(ClientFrame::CreateProject {
                req_id: format!("reg-{title}"),
                client_request_id: format!("reg-{title}"),
                title: goat2_contracts::ProjectText::parse(title).unwrap(),
                workspace_root: Some(
                    goat2_contracts::ProjectText::parse(&path.to_string_lossy()).unwrap(),
                ),
                create_workspace_root_if_missing: None,
                default_model_selection: None,
                scripts: None,
                machine: None,
            })
            .await
            .unwrap();
    }
    let local_repo = a._dir.path().join("local-repo");
    init_test_repo(&local_repo);

    let (ws_url, _ws_server) = bind_ws(a.host.clone()).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();

    let cwd = remote_repo.to_string_lossy().into_owned();
    let reply = send_and_read_ws(
        &mut ws,
        serde_json::json!({
            "type": "list_refs",
            "reqId": "r1",
            "clientRequestId": "c1",
            "cwd": cwd,
            "machine": {"nodeId": "peer-b", "name": "Studio"}
        }),
    )
    .await;
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(dialer.dialed_hosts(), vec!["peer-b"]);
    let list = &reply["value"]["listRefs"];
    assert_eq!(list["isRepo"], true);
    assert_eq!(list["hasPrimaryRemote"], true);
    let refs = list["refs"].as_array().unwrap();
    assert!(
        refs.iter()
            .any(|r| r["name"] == "main" && r["isDefault"] == true && r["current"] == false),
        "expected default branch main: {refs:?}"
    );
    assert!(
        refs.iter()
            .any(|r| r["name"] == "feature/remote-ui" && r["current"] == true),
        "expected current branch feature/remote-ui: {refs:?}"
    );
    assert!(
        refs.iter()
            .any(|r| r["name"] == "origin/release/v2" && r["isRemote"] == true),
        "expected remote ref origin/release/v2: {refs:?}"
    );

    // Multi-page cursor pagination + includeMatchingRemoteRefs + refKind over two hosts.
    let page1 = send_and_read_ws(
        &mut ws,
        serde_json::json!({
            "type": "list_refs",
            "reqId": "r2a",
            "clientRequestId": "c2a",
            "cwd": cwd,
            "limit": 1,
            "includeMatchingRemoteRefs": true,
            "machine": {"nodeId": "peer-b", "name": "Studio"}
        }),
    )
    .await;
    assert_eq!(page1["ok"], true, "{page1}");
    let next_cursor = page1["value"]["listRefs"]["nextCursor"]
        .as_u64()
        .expect("nextCursor");
    assert_eq!(next_cursor, 1);
    let page2 = send_and_read_ws(
        &mut ws,
        serde_json::json!({
            "type": "list_refs",
            "reqId": "r2b",
            "clientRequestId": "c2b",
            "cwd": cwd,
            "cursor": next_cursor,
            "limit": 1,
            "includeMatchingRemoteRefs": true,
            "machine": {"nodeId": "peer-b", "name": "Studio"}
        }),
    )
    .await;
    assert_eq!(page2["ok"], true, "{page2}");
    assert_ne!(
        page1["value"]["listRefs"]["refs"][0]["name"],
        page2["value"]["listRefs"]["refs"][0]["name"]
    );
    let remote_only = send_and_read_ws(
        &mut ws,
        serde_json::json!({
            "type": "list_refs",
            "reqId": "r2c",
            "clientRequestId": "c2c",
            "cwd": cwd,
            "query": "release",
            "refKind": "remote",
            "limit": 1,
            "machine": {"nodeId": "peer-b", "name": "Studio"}
        }),
    )
    .await;
    assert_eq!(remote_only["ok"], true, "{remote_only}");
    assert_eq!(
        remote_only["value"]["listRefs"]["refs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["origin/release/v2"]
    );

    // Non-git folder on peer answers isRepo: false.
    let non_repo = send_and_read_ws(
        &mut ws,
        serde_json::json!({
            "type": "list_refs",
            "reqId": "r3",
            "clientRequestId": "c3",
            "cwd": remote_plain.to_string_lossy(),
            "machine": {"nodeId": "peer-b", "name": "Studio"}
        }),
    )
    .await;
    assert_eq!(non_repo["ok"], true, "{non_repo}");
    assert_eq!(non_repo["value"]["listRefs"]["isRepo"], false);
    assert!(
        non_repo["value"]["listRefs"]["refs"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Relative cwd on peer is refused with invalid_request.
    let rel = send_and_read_ws(
        &mut ws,
        serde_json::json!({
            "type": "list_refs",
            "reqId": "r4",
            "clientRequestId": "c4",
            "cwd": "relative/repo",
            "machine": {"nodeId": "peer-b", "name": "Studio"}
        }),
    )
    .await;
    assert_eq!(rel["ok"], false, "{rel}");
    assert_eq!(rel["error"]["reason"], "invalid_request");

    // Machine ref naming this local host resolves locally without dialing a peer.
    let dials_before_local = dialer.dialed_hosts().len();
    let local_reply = send_and_read_ws(
        &mut ws,
        serde_json::json!({
            "type": "list_refs",
            "reqId": "r5",
            "clientRequestId": "c5",
            "cwd": local_repo.to_string_lossy(),
            "machine": {"nodeId": "peer-a", "name": "Local"}
        }),
    )
    .await;
    assert_eq!(local_reply["ok"], true, "{local_reply}");
    assert_eq!(dialer.dialed_hosts().len(), dials_before_local);
    assert_eq!(local_reply["value"]["listRefs"]["isRepo"], true);
    assert!(
        local_reply["value"]["listRefs"]["refs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "main" && r["isDefault"] == true)
    );
}

#[tokio::test]
async fn remote_list_refs_refuses_unknown_mismatch_legacy_no_dialer_and_unauthorized_peer() {
    // 1. No dialer configured -> retryable not_available.
    let solo = make_peer_with_machine("unused", &[], FakeScript::default(), false).await;
    let no_dialer_err = solo
        .host
        .remote_list_refs(
            &MachineRef {
                node_id: "peer-b".into(),
                name: "Studio".into(),
            },
            goat2_host::vcs_refs::ListRefsRequest {
                cwd: "/remote/repo".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(no_dialer_err.reason, "not_available");
    assert!(no_dialer_err.retryable);

    // Self-routing via persisted environment-id before set_machine works locally with no dialer.
    let solo_repo = solo._dir.path().join("solo-repo");
    init_test_repo(&solo_repo);
    let persisted_id =
        std::fs::read_to_string(solo._dir.path().join(goat2_fleet::identity::DEVICE_ID_FILE))
            .unwrap();
    let self_ok = solo
        .host
        .remote_list_refs(
            &MachineRef {
                node_id: persisted_id.trim().to_owned(),
                name: "Local".into(),
            },
            goat2_host::vcs_refs::ListRefsRequest {
                cwd: solo_repo.to_string_lossy().into_owned(),
                ..Default::default()
            },
        )
        .await
        .expect("persisted self id resolves locally");
    assert!(self_ok.is_repo);

    // 2. Unauthorized (non-member) peer is refused by PeerAccess on /mesh/rpc.
    let a = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    let strict_b = make_peer("peer-b", &[], FakeScript::default()).await;
    let strict_dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    strict_dialer.register("peer-b", "peer-b", strict_b.streams.clone());
    a.host.set_peer_dialer(strict_dialer);
    let unauth_err = a
        .host
        .remote_list_refs(
            &MachineRef {
                node_id: "peer-b".into(),
                name: "Studio".into(),
            },
            goat2_host::vcs_refs::ListRefsRequest {
                cwd: "/remote/repo".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(unauth_err.reason, "not_available");

    // 3. Unknown device and identity mismatch.
    let wrong = make_peer("wrong-device", &["peer-a"], FakeScript::default()).await;
    let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer.register("peer-b", "peer-b", wrong.streams.clone());
    a.host.set_peer_dialer(dialer);

    let req = || goat2_host::vcs_refs::ListRefsRequest {
        cwd: "/remote/repo".into(),
        ..Default::default()
    };

    let missing_err = a
        .host
        .remote_list_refs(
            &MachineRef {
                node_id: "missing".into(),
                name: "Studio".into(),
            },
            req(),
        )
        .await
        .unwrap_err();
    assert_eq!(missing_err.reason, "not_available");
    assert!(missing_err.retryable);
    assert!(
        missing_err.message.contains("Studio"),
        "{}",
        missing_err.message
    );

    let mismatch_err = a
        .host
        .remote_list_refs(
            &MachineRef {
                node_id: "peer-b".into(),
                name: "Studio".into(),
            },
            req(),
        )
        .await
        .unwrap_err();
    assert_eq!(mismatch_err.reason, "not_available");
    assert!(!mismatch_err.retryable);
    assert!(
        mismatch_err.message.contains("identity"),
        "{}",
        mismatch_err.message
    );

    // 4. Legacy fake peer (missing ui_list_refs/1) is refused before any RPC frame is sent.
    let sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
    a.host.set_peer_dialer(Arc::new(LegacyDialer {
        sent: sent.clone(),
        supports_ui_start: false,
    }));
    let legacy_err = a
        .host
        .remote_list_refs(
            &MachineRef {
                node_id: "peer-b".into(),
                name: "Studio".into(),
            },
            req(),
        )
        .await
        .unwrap_err();
    assert_eq!(legacy_err.reason, "not_available");
    assert!(
        legacy_err.message.contains("Studio") && legacy_err.message.contains("older"),
        "{}",
        legacy_err.message
    );
    assert!(!legacy_err.retryable);
    assert!(!sent.load(std::sync::atomic::Ordering::SeqCst));

    // 5. Receiver-side PeerRpcBody::UiListRefs fails closed without PeerAccess and rejects blank
    //    cwd, bad limit, blank/overlong query for an authorized peer.
    let caller = Peer {
        node_id: "peer-a".into(),
        name: "peer-a".into(),
    };
    let no_access_resp = goat2_host::mcp::remote_dispatch::handle_peer_rpc(
        &wrong.host,
        &caller,
        goat2_host::mcp::remote_dispatch::PeerRpcRequest {
            req_id: "no-access-req".into(),
            body: goat2_host::mcp::remote_dispatch::PeerRpcBody::UiListRefs {
                request: goat2_host::mcp::remote_dispatch::UiListRefsRequest {
                    cwd: "/remote/repo".into(),
                    query: None,
                    cursor: None,
                    include_matching_remote_refs: false,
                    ref_kind: None,
                    limit: None,
                },
            },
            brain_fence: None,
        },
    )
    .await;
    assert!(!no_access_resp.ok);
    assert_eq!(no_access_resp.error.unwrap().reason, "not_allowed");

    for bad in [
        goat2_host::mcp::remote_dispatch::UiListRefsRequest {
            cwd: "   ".into(),
            query: None,
            cursor: None,
            include_matching_remote_refs: false,
            ref_kind: None,
            limit: None,
        },
        goat2_host::mcp::remote_dispatch::UiListRefsRequest {
            cwd: "/remote/repo".into(),
            query: None,
            cursor: None,
            include_matching_remote_refs: false,
            ref_kind: None,
            limit: Some(0),
        },
        goat2_host::mcp::remote_dispatch::UiListRefsRequest {
            cwd: "/remote/repo".into(),
            query: None,
            cursor: None,
            include_matching_remote_refs: false,
            ref_kind: None,
            limit: Some(201),
        },
        goat2_host::mcp::remote_dispatch::UiListRefsRequest {
            cwd: "/remote/repo".into(),
            query: Some("  ".into()),
            cursor: None,
            include_matching_remote_refs: false,
            ref_kind: None,
            limit: None,
        },
        goat2_host::mcp::remote_dispatch::UiListRefsRequest {
            cwd: "/remote/repo".into(),
            query: Some("a".repeat(257)),
            cursor: None,
            include_matching_remote_refs: false,
            ref_kind: None,
            limit: None,
        },
    ] {
        let resp = goat2_host::mcp::remote_dispatch::handle_peer_rpc_with_access(
            &wrong.host,
            &caller,
            goat2_host::mcp::remote_dispatch::PeerRpcRequest {
                req_id: "bad-req".into(),
                body: goat2_host::mcp::remote_dispatch::PeerRpcBody::UiListRefs { request: bad },
                brain_fence: None,
            },
            Some(&wrong._access),
        )
        .await;
        assert!(!resp.ok);
        assert_eq!(resp.error.unwrap().reason, "invalid_request");
    }
}

fn local_parent(key: &str) -> ClientFrame {
    let mut frame = start("peer-b", key, "parent question");
    if let ClientFrame::StartThread { machine, .. } = &mut frame {
        *machine = None;
    }
    frame
}

fn side_chat(key: &str, parent: &goat2_contracts::ThreadId, title: &str) -> ClientFrame {
    ClientFrame::StartThread {
        additional_workspace_roots: None,
        interaction_mode: None,
        attachments: None,
        context_records: None,
        machine: Some(MachineRef {
            node_id: "peer-b".into(),
            name: "peer-b".into(),
        }),
        req_id: "request".into(),
        client_request_id: key.into(),
        kind: ThreadKind::User,
        title: Some(title.into()),
        bot_id: None,
        parent: None,
        side_chat_of: Some(parent.clone()),
        model_selection: None,
        runtime_mode: None,
        cwd: None,
        text: None,
        mode: None,
        workspace_strategy: None,
        project_id: None,
    }
}

/// ui_thread_control.side_chat_fork/1 (review R1 P1): a person's side chat of a thread on another
/// machine is started through the owner's peer-scoped start receipt: a repeat of the same key (a
/// retry after a lost reply) and a restarted origin's repeat get the same side chat, changed
/// arguments conflict, the owner's own local start with the same client key is a different request,
/// and the outcome is in the owner's persisted UI start receipts (the store and code path a launch
/// from another machine uses, which a reopened owner reads). An owner reopen itself is not run here.
#[tokio::test]
async fn a_remote_side_chat_start_replays_from_a_persisted_peer_scoped_receipt() {
    let a = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    let b = make_peer("peer-b", &["peer-a"], FakeScript::default()).await;
    let parent = b
        .host
        .command(local_parent("parent"))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer.register("peer-b", "peer-b", b.streams.clone());
    a.host.set_peer_dialer(dialer.clone());
    let first = a
        .host
        .command(side_chat("side", &parent, "Side 1"))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert_eq!(
        b.host.store().card(&first).unwrap().side_chat_of.as_ref(),
        Some(&parent)
    );
    let cards = b.host.store().cards().len();
    // The reply was lost: the same key again is the same side chat.
    let again = a
        .host
        .command(side_chat("side", &parent, "Side 1"))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert_eq!(again, first);
    let err = a
        .host
        .command(side_chat("side", &parent, "Side 2"))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "idempotency_conflict");
    // A local start on the owner with the same client key is its own request (no replay of A's).
    let local = b
        .host
        .command(local_parent("side"))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert_ne!(local, first);
    let cards = cards + 1;
    // The origin restarted.
    let restarted_a = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    restarted_a.host.set_peer_dialer(dialer.clone());
    let replay = restarted_a
        .host
        .command(side_chat("side", &parent, "Side 1"))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert_eq!(replay, first);
    // The owner keeps the outcome in its persisted UI start receipts (the store a launch from
    // another machine uses), under a key scoped to the sender.
    let receipts =
        std::fs::read_to_string(b._dir.path().join("remote-dispatch").join("state.json"))
            .unwrap_or_default();
    assert!(
        receipts.contains("peer-a:ui-side:side"),
        "persisted receipt: {receipts}"
    );
    assert_eq!(b.host.store().cards().len(), cards, "no second side chat");
}

/// GOAT 1 #3148 (P1-03.4): a phone's start of a thread on another machine, with its first message, is checked when the
/// frame arrives and sent after the dial. A phone whose access ended meanwhile creates nothing there.
#[tokio::test]
async fn a_remote_start_from_a_caller_whose_authority_ended_creates_nothing() {
    use goat2_host_mesh::caller_authority::CallerAuthority;
    let peer_a = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    let peer_b = make_peer("peer-b", &["peer-a"], FakeScript::default()).await;
    let before = peer_b.host.store().cards().len();
    let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer.register("peer-b", "peer-b", peer_b.streams.clone());
    peer_a.host.set_peer_dialer(dialer);
    let refused = CallerAuthority::new(|| false)
        .scope(
            peer_a
                .host
                .command(start("peer-b", "ui-start-revoked", "from a removed phone")),
        )
        .await
        .expect_err("refused");
    assert_eq!(refused.reason, "not_allowed", "{refused:?}");
    assert_eq!(peer_b.host.store().cards().len(), before);
    // Still allowed: the start goes through.
    CallerAuthority::new(|| true)
        .scope(
            peer_a
                .host
                .command(start("peer-b", "ui-start-allowed", "from a listed phone")),
        )
        .await
        .expect("allowed start");
    assert_eq!(peer_b.host.store().cards().len(), before + 1);
}

// Lane RP (owner P0 2026-12-07): Add project on another machine. Two real hosts over the Pen 2 peer stack: the person's
// host (peer-a) relays browse / open / create to peer-b, the machine New chat runs on, and the project is made there.
fn on_studio() -> serde_json::Value {
    serde_json::json!({"nodeId": "peer-b", "name": "Studio"})
}

#[tokio::test]
async fn remote_add_project_browses_opens_and_creates_on_the_chosen_machine() {
    let a = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    let b = make_peer("peer-b", &["peer-a"], FakeScript::default()).await;
    let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer.register("peer-b", "peer-b", b.streams.clone());
    a.host.set_peer_dialer(dialer.clone());

    // The person's host tells its UI that peer-b takes Add project, from peer-b's own hello.
    let options = a.host.command(options("peer-b")).await.unwrap();
    assert!(options.machine_new_thread_options.unwrap().add_project);

    let existing = b._dir.path().join("existing-app");
    std::fs::create_dir(&existing).unwrap();
    let local_before = a.host.watch_projects().unwrap().borrow().len();
    let (ws_url, _ws_server) = bind_ws(a.host.clone()).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();

    // Browse lists peer-b's folders (this machine's UI socket routes it before the local browse).
    let browse = send_and_read_ws(
        &mut ws,
        serde_json::json!({
            "type": "browse_directory", "reqId": "rb", "clientRequestId": "cb",
            "partialPath": format!("{}/", b._dir.path().display()), "machine": on_studio()
        }),
    )
    .await;
    assert_eq!(browse["ok"], true, "{browse}");
    let names: Vec<&str> = browse["value"]["directoryBrowse"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["name"].as_str())
        .collect();
    assert!(names.contains(&"existing-app"), "{browse}");

    // Opening a folder there makes peer-b's project, never one here.
    let opened = send_and_read_ws(
        &mut ws,
        serde_json::json!({
            "type": "open_project_folder", "reqId": "ro", "clientRequestId": "co",
            "workspaceRoot": existing.to_string_lossy(), "machine": on_studio()
        }),
    )
    .await;
    assert_eq!(opened["ok"], true, "{opened}");
    assert_eq!(opened["value"]["projectOpened"]["created"], true);
    let opened_id = opened["value"]["projectOpened"]["project"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        b.host
            .watch_projects()
            .unwrap()
            .borrow()
            .iter()
            .any(|p| p.id.as_str() == opened_id)
    );

    // A new folder (Create & Add) is made on peer-b, through the command path too.
    let fresh = b._dir.path().join("fresh-app");
    let created = a
        .host
        .command(ClientFrame::CreateProject {
            req_id: "rc".into(),
            client_request_id: "cc".into(),
            title: goat2_contracts::ProjectText::parse("fresh-app").unwrap(),
            workspace_root: Some(
                goat2_contracts::ProjectText::parse(&fresh.to_string_lossy()).unwrap(),
            ),
            create_workspace_root_if_missing: Some(true),
            default_model_selection: None,
            scripts: None,
            machine: Some(MachineRef {
                node_id: "peer-b".into(),
                name: "Studio".into(),
            }),
        })
        .await
        .expect("create on peer-b");
    let created = created.project_created.expect("projectCreated");
    assert!(fresh.is_dir(), "the folder is made on peer-b");
    assert!(
        b.host
            .watch_projects()
            .unwrap()
            .borrow()
            .iter()
            .any(|p| p.id == created.project.id)
    );
    assert_eq!(
        a.host.watch_projects().unwrap().borrow().len(),
        local_before
    );
}

#[tokio::test]
async fn remote_add_project_is_refused_in_place_for_an_older_machine_before_anything_is_sent() {
    let a = make_peer("peer-a", &[], FakeScript::default()).await;
    let sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
    a.host.set_peer_dialer(Arc::new(LegacyDialer {
        sent: sent.clone(),
        supports_ui_start: true,
    }));
    let err = a
        .host
        .command(ClientFrame::OpenProjectFolder {
            req_id: "r".into(),
            client_request_id: "c".into(),
            workspace_root: goat2_contracts::ProjectText::parse("/srv/app").unwrap(),
            machine: Some(MachineRef {
                node_id: "peer-b".into(),
                name: "Studio".into(),
            }),
        })
        .await
        .unwrap_err();
    assert_eq!(err.reason, "remote_outdated", "{err:?}");
    assert!(
        err.message.contains("Studio") && err.message.contains("update it from Fleet"),
        "{}",
        err.message
    );
    assert!(
        !sent.load(std::sync::atomic::Ordering::SeqCst),
        "nothing reaches an older machine"
    );
    assert!(
        a.host.watch_projects().unwrap().borrow().is_empty(),
        "nothing is added here instead"
    );
}

/// Add project's New folder on another machine: the UI socket sends it to peer-b, which makes the folder in the
/// folder being browsed there (never here) and answers its full path; a taken name is refused there.
#[tokio::test]
async fn remote_add_project_new_folder_is_made_on_the_chosen_machine() {
    let a = make_peer("peer-a", &["peer-b"], FakeScript::default()).await;
    let b = make_peer("peer-b", &["peer-a"], FakeScript::default()).await;
    let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer.register("peer-b", "peer-b", b.streams.clone());
    a.host.set_peer_dialer(dialer.clone());
    let browsed = tempfile::tempdir().unwrap();
    let parent = std::fs::canonicalize(browsed.path()).unwrap();
    let (ws_url, _ws_server) = bind_ws(a.host.clone()).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    let frame = |req: &str, key: &str, name: &str| {
        serde_json::json!({
            "type": "create_directory", "reqId": req, "clientRequestId": key,
            "parentPath": format!("{}/", parent.display()), "name": name, "machine": on_studio()
        })
    };
    let made = send_and_read_ws(&mut ws, frame("rn", "cn", "fresh-app")).await;
    assert_eq!(made["ok"], true, "{made}");
    assert_eq!(made["value"]["directoryCreated"]["name"], "fresh-app");
    assert_eq!(
        made["value"]["directoryCreated"]["fullPath"],
        parent.join("fresh-app").to_string_lossy().as_ref()
    );
    assert!(parent.join("fresh-app").is_dir());
    let taken = send_and_read_ws(&mut ws, frame("rt", "ct", "fresh-app")).await;
    assert_eq!(taken["ok"], false, "{taken}");
    assert_eq!(taken["error"]["reason"], "already_exists", "{taken}");
    // Into peer-b's own data folder: refused there.
    let protected = send_and_read_ws(
        &mut ws,
        serde_json::json!({
            "type": "create_directory", "reqId": "rp", "clientRequestId": "cp",
            "parentPath": b._dir.path().to_string_lossy(), "name": "x", "machine": on_studio()
        }),
    )
    .await;
    assert_eq!(
        protected["error"]["reason"], "protected_location",
        "{protected}"
    );
    assert!(!b._dir.path().join("x").exists());
}

/// P1-5: `UiStartThread`, direct `StartThread`, and `SendMessage` enforce repo-source placement
/// rules and the `remote_dispatch.repo_bootstrap/1` peer capability gate before sending frames or
/// persisting ownership.
#[tokio::test]
async fn ui_start_and_send_message_enforce_repo_source_placement_and_capability_gate() {
    use goat2_contracts::{GithubRepoSlug, HostFrame, MeshHello, WorkspaceStrategy};
    use tokio_tungstenite::tungstenite::Message;

    let a = make_peer("peer-a", &["peer-legacy"], FakeScript::default()).await;

    // 1. Direct local StartThread combining cwd + githubRepo is refused.
    let mut bad_local = start("peer-a", "bad-local-cwd", "hello");
    if let ClientFrame::StartThread {
        machine,
        cwd,
        workspace_strategy,
        ..
    } = &mut bad_local
    {
        *machine = None;
        *cwd = Some("/tmp".into());
        *workspace_strategy = Some(WorkspaceStrategy::Worktree {
            base_ref: None,
            branch: None,
            start_from_origin: None,
            submodules: None,
            repo_url: None,
            github_repo: Some(GithubRepoSlug::parse("owner/repo").unwrap()),
        });
    }
    let err = a.host.command(bad_local).await.unwrap_err();
    assert_eq!(err.reason, "invalid_request", "{err:?}");

    // 2. SendMessage carrying githubRepo is refused.
    let mut ok_local = start("peer-a", "plain-local", "");
    if let ClientFrame::StartThread {
        machine, text, cwd, ..
    } = &mut ok_local
    {
        *machine = None;
        *text = None;
        *cwd = Some(a._dir.path().to_string_lossy().into_owned());
    }
    let tid = a
        .host
        .command(ok_local)
        .await
        .expect("plain local start succeeds")
        .thread_id
        .expect("thread id");
    let send_repo: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "send_input",
        "reqId": "r-send-repo",
        "clientRequestId": "c-send-repo",
        "threadId": tid,
        "text": "hello",
        "mode": "followup",
        "workspaceStrategy": { "type": "worktree", "githubRepo": "owner/repo" }
    }))
    .unwrap();
    let err = a.host.command(send_repo).await.unwrap_err();
    assert_eq!(err.reason, "invalid_request", "{err:?}");

    // 3. Remote UI start with githubRepo targeting a peer that advertises ui_start/1 but lacks
    //    remote_dispatch.repo_bootstrap/1 is refused BEFORE sending any RPC frame.
    let sent_frame = Arc::new(Mutex::new(false));
    struct LegacyUiPeerDialer {
        sent_frame: Arc<Mutex<bool>>,
    }
    #[async_trait]
    impl PeerDialer for LegacyUiPeerDialer {
        fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
            (device_id == "peer-legacy").then(|| "peer-legacy".to_owned())
        }
        async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            let (client, server) = tokio::io::duplex(1 << 16);
            let sent = self.sent_frame.clone();
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                let hello = HostFrame::MeshHello {
                    hello: MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: vec![
                            goat2_host::ws::peer::MESH_CAP_REMOTE_DISPATCH.into(),
                            goat2_host::ws::peer::MESH_CAP_UI_START_THREAD.into(),
                        ],
                        host_version: "0.0.0-legacy".into(),
                    },
                    machine: serde_json::from_value(serde_json::json!({
                        "nodeId": "peer-legacy",
                        "name": "Legacy UI Peer"
                    }))
                    .unwrap(),
                };
                ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                    .await
                    .unwrap();
                if let Some(Ok(Message::Text(_))) = ws.next().await {
                    *sent.lock().unwrap() = true;
                }
            });
            Ok(OpenedPeerStream {
                stream: peer_io(Vec::new(), client),
                peer_node_id: "peer-legacy".into(),
                peer_name: host.to_owned(),
                expect_device: Some("peer-legacy".into()),
            })
        }
    }
    a.host.set_peer_dialer(Arc::new(LegacyUiPeerDialer {
        sent_frame: sent_frame.clone(),
    }));
    let mut remote_repo_start = start("peer-legacy", "ui-repo-legacy", "hello");
    if let ClientFrame::StartThread {
        workspace_strategy,
        cwd,
        project_id,
        ..
    } = &mut remote_repo_start
    {
        *cwd = None;
        *project_id = None;
        *workspace_strategy = Some(WorkspaceStrategy::Worktree {
            base_ref: None,
            branch: None,
            start_from_origin: None,
            submodules: None,
            repo_url: None,
            github_repo: Some(GithubRepoSlug::parse("owner/repo").unwrap()),
        });
    }
    let err = a.host.command(remote_repo_start).await.unwrap_err();
    assert_eq!(err.reason, "not_available", "{err:?}");
    assert!(
        err.message.contains("cannot bootstrap repositories"),
        "{}",
        err.message
    );
    assert!(
        !*sent_frame.lock().unwrap(),
        "UiStartThread with repo source must not reach a peer lacking remote_dispatch.repo_bootstrap/1"
    );

    // 4. Remote send_input carrying githubRepo is rejected at origin BEFORE sending any frame (P1-4).
    let remote_send_repo: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "send_input",
        "reqId": "r-remote-send-repo",
        "clientRequestId": "c-remote-send-repo",
        "threadId": "thr_remote_1",
        "machine": { "nodeId": "peer-legacy", "name": "Legacy UI Peer" },
        "text": "hello",
        "mode": "followup",
        "workspaceStrategy": { "type": "worktree", "githubRepo": "owner/repo" }
    }))
    .unwrap();
    let err = a.host.command(remote_send_repo).await.unwrap_err();
    assert_eq!(err.reason, "invalid_request", "{err:?}");
    assert!(
        !*sent_frame.lock().unwrap(),
        "remote send_input with repo source must be refused locally before RPC transmission"
    );
}
