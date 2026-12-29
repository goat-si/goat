//! End-to-end two-host MCP integration tests for machine-scoped settings and provider tools
//! (`environment.settings_read`, `environment.settings_update`, `provider.list`,
//! `provider.diagnose`, `provider.addable_list`, `provider.set_enabled`, `provider.update`,
//! `provider.set_default`, `provider.check` with `host`).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    ClientFrame, HostFrame, HostSettings, LogEvent, MachineRef, MeshHello,
    ProviderEnvironmentPatch, ProviderInstanceId, ProviderProbeResult, RequestKind, RequestOpened,
    RequestOrigin, RequestOutcome, RuntimeMode, ThreadKind, TurnItem,
};
use goat2_host::api::{
    BotProfile, CardUpdate, Command, CommandReply, McpHost, StreamingItem, ThreadLive, WsHost,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::EngineFactory;
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::http_guard::McpChallengeStore;
use goat2_host::mcp::remote_dispatch::{
    OpenedPeerStream, PeerDialer, PeerRpcRequest, PeerRpcResponse, RemoteDialError,
};
use goat2_host::providers::ProviderList;
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{
    MESH_CAP_REMOTE_DISPATCH, MESH_CAP_UI_REMOTE_SETTINGS, Peer, PeerAccess, PeerIo, PeerRole,
    peer_io, peer_router, serve_peers,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, watch};
use tokio_tungstenite::tungstenite::Message;

fn sample_probe(version: &str, model: &str) -> ProviderProbeResult {
    serde_json::from_value(json!({
        "installed": true,
        "version": version,
        "status": "ready",
        "auth": { "status": "authenticated", "type": "chatgpt" },
        "models": [{
            "slug": model,
            "name": model,
            "isCustom": false,
            "isDefault": true,
            "capabilities": null
        }],
        "checkedAt": "2026-12-04T00:00:00Z"
    }))
    .unwrap()
}

struct BoundHost {
    host: Host,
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
    async fn command(&self, frame: Command) -> CommandReply {
        self.host.command(frame).await
    }
    fn this_machine(&self) -> Option<MachineRef> {
        self.host.this_machine()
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
    fn peer_device_id(&self, peer_node_id: &str) -> Option<String> {
        (peer_node_id == "node-a").then(|| "device-a".to_owned())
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
    online: std::sync::atomic::AtomicBool,
    peer_name: String,
    dials: std::sync::atomic::AtomicUsize,
    /// When non-zero, fail any dial once the 1-based dial counter reaches this number.
    fail_from_dial: std::sync::atomic::AtomicUsize,
    /// When non-zero, accept the stream on this exact 1-based dial, read one RPC frame,
    /// and drop the socket without replying (simulating mid-flight drop -> unknown_outcome).
    drop_after_receive_dial: std::sync::atomic::AtomicUsize,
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

    fn bound_peers(&self) -> Vec<String> {
        vec!["node-b".to_owned()]
    }

    fn bound_peer_identity(&self, node_id: &str) -> Option<(String, String)> {
        if node_id == "node-b" {
            Some(("device-b".to_owned(), self.peer_name.clone()))
        } else {
            None
        }
    }

    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let count = self.dials.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let fail_from = self
            .fail_from_dial
            .load(std::sync::atomic::Ordering::SeqCst);
        if fail_from != 0 && count >= fail_from {
            return Err(RemoteDialError::Unreachable(format!(
                "injected dial failure on attempt {count}"
            )));
        }
        if (host != "device-b" && host != "node-b")
            || !self.online.load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(RemoteDialError::UnknownPeer(host.to_owned()));
        }
        let drop_on = self
            .drop_after_receive_dial
            .load(std::sync::atomic::Ordering::SeqCst);
        if drop_on != 0 && count == drop_on {
            let (client, server) = tokio::io::duplex(1 << 16);
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                let server_hello = HostFrame::MeshHello {
                    hello: MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: vec![
                            MESH_CAP_REMOTE_DISPATCH.into(),
                            MESH_CAP_UI_REMOTE_SETTINGS.into(),
                        ],
                        host_version: "0.1.0".into(),
                    },
                    machine: MachineRef {
                        node_id: "device-b".into(),
                        name: "Mac B".into(),
                    },
                };
                ws.send(Message::Text(
                    serde_json::to_string(&server_hello).unwrap().into(),
                ))
                .await
                .unwrap();
                // Receive the mutating RPC request, then drop without replying.
                let _ = ws.next().await;
                drop(ws);
            });
            return Ok(OpenedPeerStream {
                stream: peer_io(Vec::new(), client),
                peer_node_id: "node-b".into(),
                peer_name: self.peer_name.clone(),
                expect_device: Some("device-b".into()),
            });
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
            peer_name: self.peer_name.clone(),
            expect_device: Some("device-b".into()),
        })
    }
}

struct TestHost {
    host: Host,
    codex: FakeEngine,
    _dir: tempfile::TempDir,
}

async fn open_host_with_extra_drivers(
    device: &str,
    name: &str,
    version: &str,
    model: &str,
    extra_drivers: &[&str],
) -> TestHost {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        grant_wait: Duration::ZERO,
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
            .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
            .with_ws_remote(std::sync::Arc::new(goat2_host_ws::WsRemoteDispatch))
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    codex.set_probe(Ok(sample_probe(version, model)));
    let mut factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::from([(
        "codex".to_owned(),
        Arc::new(codex.clone()) as Arc<dyn EngineFactory>,
    )]);
    for driver in extra_drivers {
        let extra = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        extra.set_probe(Ok(sample_probe(version, &format!("{driver}-model"))));
        factories.insert(
            (*driver).to_owned(),
            Arc::new(extra) as Arc<dyn EngineFactory>,
        );
    }
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.set_machine(MachineRef {
        node_id: device.to_owned(),
        name: name.to_owned(),
    });
    host.start(&[]).await.unwrap();
    host.command(ClientFrame::RefreshProviders {
        cwd: None,
        req_id: "init".into(),
        client_request_id: format!("init-{device}"),
        instance_id: None,
        refresh_models: Some(true),
        machine: None,
    })
    .await
    .unwrap();
    TestHost {
        host,
        codex,
        _dir: dir,
    }
}

struct McpMesh {
    a: TestHost,
    b: TestHost,
    access: Arc<PeerAccess>,
    dialer: Arc<LoopbackDialer>,
    mcp_url: String,
    peer_server: tokio::task::JoinHandle<()>,
    mcp_server: tokio::task::JoinHandle<()>,
}

impl McpMesh {
    async fn new() -> Self {
        Self::new_custom("Mac A", "Mac B", &[], &[]).await
    }

    async fn new_custom(
        name_a: &str,
        name_b: &str,
        extra_drivers_a: &[&str],
        extra_drivers_b: &[&str],
    ) -> Self {
        let a = open_host_with_extra_drivers(
            "device-a",
            name_a,
            "1.0.0-a",
            "gpt-a-model",
            extra_drivers_a,
        )
        .await;
        let b = open_host_with_extra_drivers(
            "device-b",
            name_b,
            "2.0.0-b",
            "gpt-b-model",
            extra_drivers_b,
        )
        .await;
        let bound = Arc::new(BoundHost {
            host: b.host.clone(),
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
            peer_router(bound, access.clone(), WsOptions::default()),
        ));
        let dialer = Arc::new(LoopbackDialer {
            streams,
            online: std::sync::atomic::AtomicBool::new(true),
            peer_name: name_b.to_owned(),
            dials: std::sync::atomic::AtomicUsize::new(0),
            fail_from_dial: std::sync::atomic::AtomicUsize::new(0),
            drop_after_receive_dial: std::sync::atomic::AtomicUsize::new(0),
        });
        a.host.set_peer_dialer(dialer.clone());

        let router = goat2_host::mcp::router_with_challenge_store(
            Arc::new(goat2_host_mcp_dispatch::McpSurface(a.host.clone())),
            Arc::new(McpChallengeStore::new()),
            false,
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mcp_url = format!("http://{addr}/mcp");
        a.host.set_mcp_url(mcp_url.clone());
        let mcp_server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        Self {
            a,
            b,
            access,
            dialer,
            mcp_url,
            peer_server,
            mcp_server,
        }
    }

    async fn start_thread(
        &self,
        title: &str,
        mode: RuntimeMode,
    ) -> (goat2_contracts::ThreadId, String) {
        let reply = self
            .a
            .host
            .command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                req_id: format!("st-{title}"),
                client_request_id: format!("st-{title}"),
                kind: ThreadKind::User,
                title: Some(title.to_owned()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(goat2_contracts::ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-a-model".into(),
                    options: None,
                }),
                runtime_mode: Some(mode),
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
            .unwrap();
        let tid = reply.thread_id.unwrap();
        let start = tokio::time::Instant::now();
        let token = loop {
            if let Some(t) = self
                .a
                .codex
                .calls()
                .into_iter()
                .rev()
                .find_map(|c| match c {
                    FakeCall::Start {
                        thread_id,
                        mcp_token,
                        ..
                    } if thread_id == tid => Some(mcp_token),
                    _ => None,
                })
                && let Some(grant) = self.a.host.mcp().grant(&t)
                && self.a.host.mcp().caller(&grant).await.is_ok()
            {
                break t;
            }
            assert!(start.elapsed() < Duration::from_secs(15), "no MCP token");
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        (tid, token)
    }

    async fn close(self) {
        self.peer_server.abort();
        self.mcp_server.abort();
        self.a.host.shutdown().await;
        self.b.host.shutdown().await;
    }
}

async fn goat_call(mcp_url: &str, token: &str, path: &str, args: Value) -> Value {
    let client = reqwest::Client::new();
    let res = client
        .post(mcp_url)
        .bearer_auth(token)
        .header("accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "goat_call",
                "arguments": {
                    "path": path,
                    "args": args
                }
            }
        }))
        .send()
        .await
        .unwrap();
    let body: Value = res.json().await.unwrap();
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("unexpected MCP response: {body}"));
    serde_json::from_str(goat2_contracts::untrusted::untrusted_tool_json_text(text))
        .unwrap_or_else(|e| panic!("bad JSON ({e}): {text}"))
}

#[tokio::test]
async fn mcp_remote_settings_read_and_update_only_affect_target_machine_and_gate_approvals() {
    let mesh = McpMesh::new().await;
    let (_tid, full_token) = mesh.start_thread("full", RuntimeMode::FullAccess).await;

    // Seed a distinct setting on Mac B only.
    mesh.b
        .host
        .command(ClientFrame::UpdateSettings {
            github_account_choices: None,
            github_account_choice_patch: None,
            pull_request_watch_policy: None,
            req_id: "seed-b".into(),
            client_request_id: "seed-b".into(),
            provider_order: None,
            set_model_favorites: None,
            allowed_model_providers: None,
            driver_default_accounts: None,
            provider_account_order: None,
            paused_accounts: None,
            automatic_account_switching: None,
            exclude_api_keys_from_auto_switch: None,
            codex_allow_extra_credits: None,
            running_session_switch_policy: None,
            claude_oauth_usage_checks: None,
            remote_live_access: None,
            notifications: None,
            machine: None,
            goat_bot_alerts: None,
            proactive_bot: None,
            storage_cleanup: None,
            worktree_cleanup: None,
            snooze_presets: None,
            snooze_limited_threads: None,
            auto_resume_limited_threads: None,
            sidebar_auto_settle_on_merge: None,
            sidebar_auto_settle_keep_pull_requests: None,
            keep_awake_while_agents_work: None,
            keep_awake_display: None,
            artifact_storage_limit_gib: None,
            project_server_idle_minutes: None,
            project_server_max_per_project: None,
            project_server_max_global: None,
            project_server_memory_cap_mib: None,
            hub_standby_replication: None,
            hub_standby_machines: None,
            lan_connections: None,
            public_webhook_base_url: None,
            direct_mode: None,
            automatic_runtime_updates: None,
            automatic_server_updates: None,
            automatic_update_window: None,
            computer_use_enabled: None,
            cua_strict_input_guards: None,
            enable_computer_screen_capture: None,
            final_confirm: None,
            vault_fence_enabled: None,
            enforce_workspace_transfer_in_full_access: None,
            default_execution_machine: None,
            prompt_suggestions: None,
            enable_agent_browser_access: None,
            blocked_browser_hosts: None,
            browser_capture_redaction: None,
            show_agent_cursor: None,
            cursor_name_label: None,
            cursor_window_border: None,
            new_worktrees_start_from_origin: Some(false),
            text_generation_model_selection: None,
            source_control_writing_style: None,
            source_control_custom_instructions: None,
            follow_change_request_templates: None,
            thread_title_instructions: Some("Mac B title rules".into()),
            disabled_global_skills: None,
            agent_tool_listing: None,
            enable_agent_theme_writes: None,
            mcp_lazy_start_servers: None,
            mcp_eager_servers: None,
            disabled_built_in_skills: None,
            memory_enabled: None,
            memory_sync_enabled: None,
            memory_episodic_retention: None,
            memory_dream_enabled: None,
            memory_dream_require_l1_approval: None,
            memory_dream_model: None,
            memory_dream_authorized_providers: None,
            memory_semantic_enabled: None,
            automatic_git_fetch_interval: None,
        })
        .await
        .unwrap();

    // 1. Read remote settings on Mac B via MCP.
    let read_b = goat_call(
        &mesh.mcp_url,
        &full_token,
        "environment.settings_read",
        json!({
            "host": "device-b",
            "keys": ["newWorktreesStartFromOrigin", "threadTitleInstructions", "computerUseEnabled"]
        }),
    )
    .await;
    assert_eq!(read_b["status"], "ok", "{read_b}");
    assert_eq!(read_b["value"]["machine"]["nodeId"], "device-b", "{read_b}");
    let entries = read_b["value"]["settings"].as_array().unwrap();
    let find_val = |k: &str| {
        entries
            .iter()
            .find(|e| e["key"] == k)
            .map(|e| &e["value"])
            .cloned()
    };
    assert_eq!(find_val("newWorktreesStartFromOrigin"), Some(json!(false)));
    assert_eq!(
        find_val("threadTitleInstructions"),
        Some(json!("Mac B title rules"))
    );
    assert_eq!(find_val("computerUseEnabled"), Some(json!(true)));

    // 2. Update settings on Mac B via MCP; Mac A must remain unchanged.
    let upd_b = goat_call(
        &mesh.mcp_url,
        &full_token,
        "environment.settings_update",
        json!({
            "host": "device-b",
            "patch": { "computerUseEnabled": false },
            "clientRequestId": "mcp-upd-b-1"
        }),
    )
    .await;
    assert_eq!(upd_b["status"], "ok", "{upd_b}");
    assert_eq!(upd_b["value"]["machine"]["nodeId"], "device-b", "{upd_b}");
    assert!(
        WsHost::watch_settings(&mesh.a.host)
            .borrow()
            .computer_use_enabled,
        "Mac A must stay untouched"
    );
    assert!(
        !WsHost::watch_settings(&mesh.b.host)
            .borrow()
            .computer_use_enabled,
        "Mac B must be updated"
    );

    // 3. Disallowed / unknown keys fail BEFORE approval even on remote target.
    let (gated_tid, gated_token) = mesh
        .start_thread("gated", RuntimeMode::ApprovalRequired)
        .await;
    let bad_key = goat_call(
        &mesh.mcp_url,
        &gated_token,
        "environment.settings_update",
        json!({
            "host": "device-b",
            "patch": { "notARealKey": true },
            "clientRequestId": "bad-key-remote"
        }),
    )
    .await;
    assert_eq!(bad_key["status"], "error", "{bad_key}");

    // 4. Local "Always allow" (`AcceptForSession`) must NOT silently authorize remote Mac B.
    let local_needs = goat_call(
        &mesh.mcp_url,
        &gated_token,
        "environment.settings_update",
        json!({
            "patch": { "computerUseEnabled": false },
            "clientRequestId": "gated-upd-local"
        }),
    )
    .await;
    assert_eq!(local_needs["status"], "needs_human", "{local_needs}");
    let local_handoff = local_needs["handoff"]["handoffId"]
        .as_str()
        .expect("local handoffId")
        .to_owned();
    mesh.a
        .host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "ans-local".into(),
            client_request_id: "ans-local".into(),
            thread_id: gated_tid.clone(),
            request_id: local_handoff.into(),
            outcome: RequestOutcome::AcceptForSession,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    let local_ok = goat_call(
        &mesh.mcp_url,
        &gated_token,
        "environment.settings_update",
        json!({
            "patch": { "computerUseEnabled": false },
            "clientRequestId": "gated-upd-local"
        }),
    )
    .await;
    assert_eq!(local_ok["status"], "ok", "{local_ok}");

    // Outside full-access, remote update still opens a separate approval card naming Mac B.
    let needs = goat_call(
        &mesh.mcp_url,
        &gated_token,
        "environment.settings_update",
        json!({
            "host": "device-b",
            "patch": { "newWorktreesStartFromOrigin": true },
            "clientRequestId": "gated-upd-b"
        }),
    )
    .await;
    assert_eq!(needs["status"], "needs_human", "{needs}");
    let handoff_id = needs["handoff"]["handoffId"]
        .as_str()
        .expect("handoffId present")
        .to_owned();
    let opened: RequestOpened = mesh
        .a
        .host
        .store()
        .read_after(&gated_tid, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::RequestOpened(opened)
                if opened.kind == RequestKind::Approval
                    && opened.origin == Some(RequestOrigin::Engine)
                    && opened.request_id.as_str() == handoff_id =>
            {
                Some(opened)
            }
            _ => None,
        })
        .next()
        .expect("expected pending approval request");
    let prompt_text = format!(
        "{} {}",
        opened.summary,
        opened.context.as_deref().unwrap_or("")
    );
    assert!(
        prompt_text.contains("device-b") || prompt_text.contains("Mac B"),
        "approval prompt must name remote machine: {prompt_text}"
    );
    // Approve once and retry with the exact same clientRequestId (must not have been burned).
    mesh.a
        .host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "ans-1".into(),
            client_request_id: "ans-1".into(),
            thread_id: gated_tid,
            request_id: handoff_id.into(),
            outcome: RequestOutcome::Accept,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    let approved = goat_call(
        &mesh.mcp_url,
        &gated_token,
        "environment.settings_update",
        json!({
            "host": "device-b",
            "patch": { "newWorktreesStartFromOrigin": true },
            "clientRequestId": "gated-upd-b"
        }),
    )
    .await;
    assert_eq!(approved["status"], "ok", "{approved}");
    assert!(
        WsHost::watch_settings(&mesh.b.host)
            .borrow()
            .new_worktrees_start_from_origin
    );

    mesh.close().await;
}

fn setting_step(id: &str, host: Option<&str>, key: &str, value: Value) -> Value {
    let action = json!({ "type": "update_setting", "key": key, "value": value });
    let mut step = json!({ "id": id, "action": action });
    if let Some(host) = host {
        step["host"] = json!(host);
    }
    step
}

/// control.run changes two machines at once, and outside full access it asks for each of them before either changes.
#[tokio::test]
async fn mcp_control_run_covers_two_machines_and_asks_for_each() {
    let mesh = McpMesh::new().await;
    let suggestions = |host: &TestHost| {
        WsHost::watch_settings(&host.host)
            .borrow()
            .prompt_suggestions
    };
    let plan = |value: bool| {
        let steps = [
            setting_step("here", None, "promptSuggestions", json!(value)),
            setting_step("there", Some("Mac B"), "promptSuggestions", json!(value)),
        ];
        json!({ "schema": 1, "steps": steps, "maxParallel": 2 })
    };
    let (_, full) = mesh.start_thread("full", RuntimeMode::FullAccess).await;
    let call = async |token: &str, path: &str, args: Value| {
        goat_call(&mesh.mcp_url, token, path, args).await
    };

    let preview = call(&full, "control.plan", json!({ "plan": plan(false) })).await;
    assert_eq!(preview["status"], "ok", "{preview}");
    let preview = &preview["value"];
    assert_eq!(preview["plan"]["steps"][1]["host"], "device-b", "{preview}");
    assert_eq!(preview["steps"][1]["machine"]["nodeId"], "device-b");
    assert_eq!(preview["steps"][1]["available"], json!(true));
    assert!(suggestions(&mesh.a) && suggestions(&mesh.b));

    let args = json!({
        "plan": preview["plan"], "planHash": preview["planHash"], "clientRequestId": "two-1",
    });
    let ran = call(&full, "control.run", args.clone()).await;
    assert_eq!(ran["value"]["state"], "applied", "{ran}");
    assert!(!suggestions(&mesh.a) && !suggestions(&mesh.b));
    let replayed = call(&full, "control.run", args).await;
    assert_eq!(replayed["value"]["runId"], ran["value"]["runId"]);
    let status = call(&full, "control.status", json!({})).await;
    let machines = status["value"]["machines"].as_array().unwrap();
    assert_eq!(machines.len(), 2, "{status}");
    assert!(
        machines
            .iter()
            .all(|m| m["steps"] == json!({ "applied": 1 }))
    );
    let runs = status["value"]["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["steps"][1]["holds"], json!(true), "{status}");

    let (thread, gated) = mesh
        .start_thread("gated", RuntimeMode::ApprovalRequired)
        .await;
    let args = json!({ "plan": plan(true), "clientRequestId": "two-2" });
    let mut asked = Vec::new();
    for round in 0..2 {
        let needs = call(&gated, "control.run", args.clone()).await;
        assert_eq!(needs["status"], "needs_human", "{needs}");
        assert_eq!(needs["handoff"]["kind"], "approval", "{needs}");
        assert!(!suggestions(&mesh.a) && !suggestions(&mesh.b));
        let id = needs["handoff"]["handoffId"].as_str().unwrap().to_owned();
        assert!(!asked.contains(&id), "each machine has its own card");
        asked.push(id.clone());
        mesh.a
            .host
            .command(ClientFrame::ResolveRequest {
                machine: None,
                req_id: "answer".into(),
                client_request_id: format!("answer-{round}"),
                thread_id: thread.clone(),
                request_id: id.into(),
                outcome: RequestOutcome::Accept,
                text: None,
                answers: None,
                option_id: None,
            })
            .await
            .unwrap();
    }
    let ran = call(&gated, "control.run", args).await;
    assert_eq!(ran["value"]["state"], "applied", "{ran}");
    assert!(suggestions(&mesh.a) && suggestions(&mesh.b));

    // One click covers a plan with a step for a person on the other machine, and applies it on both.
    let steps = [
        setting_step("here", None, "promptSuggestions", json!(false)),
        setting_step(
            "there",
            Some("device-b"),
            "publicWebhookBaseUrl",
            json!("https://b.example.com"),
        ),
        json!({ "id": "account", "host": "device-b", "action": {
            "type": "set_default_account", "driver": "codex", "instanceId": "codex",
            "expected": { "email": "someone@example.com" },
        }}),
    ];
    let args = json!({
        "plan": { "schema": 1, "steps": steps, "maxParallel": 1 }, "clientRequestId": "two-3",
    });
    let (thread, token) = mesh.start_thread("asks", RuntimeMode::FullAccess).await;
    let click = async {
        let id = loop {
            let open = mesh.a.host.store().fold(&thread).unwrap().open_requests;
            if let Some(request) = open.first() {
                assert!(request.context.as_ref().unwrap().contains("Mac B"));
                break request.request_id.clone();
            }
            // discipline-allow: test-fixed-sleep bounded poll (30 s below) until the card is open
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        assert!(suggestions(&mesh.a), "nothing runs before the click");
        let frame = ClientFrame::ResolveRequest {
            machine: None,
            req_id: "answer".into(),
            client_request_id: "answer-click".into(),
            thread_id: thread.clone(),
            request_id: id,
            outcome: RequestOutcome::Accept,
            text: None,
            answers: None,
            option_id: None,
        };
        mesh.a.host.command(frame).await.unwrap();
    };
    let both = async { tokio::join!(call(&token, "control.run", args.clone()), click) };
    let (ran, ()) = tokio::time::timeout(Duration::from_secs(30), both)
        .await
        .expect("the click applies the plan");
    let steps = ran["value"]["steps"].as_array().expect("steps").clone();
    assert_eq!(steps[0]["state"], "applied", "{ran}");
    assert_eq!(steps[1]["state"], "applied", "{ran}");
    assert!(!suggestions(&mesh.a));
    // The other machine compares the account itself and says so without the address.
    assert_eq!(ran["value"]["state"], "partial", "{ran}");
    assert_eq!(steps[2]["state"], "failed", "{ran}");
    assert_eq!(steps[2]["reason"], "identity_unconfirmed", "{ran}");
    assert!(!ran.to_string().contains("someone@"), "{ran}");
    let replayed = call(&token, "control.run", args).await;
    assert_eq!(replayed["value"]["receiptId"], ran["value"]["receiptId"]);

    mesh.close().await;
}

/// #4146: an agent never turns computer use on, on another machine either. The refusal
/// (`setting_person_only_enable`) comes from validating the patch on the sending host, before the
/// write gate, so an approval-required thread gets no approval card for it, a full-access thread is
/// refused too, and Mac B stays off.
#[tokio::test]
async fn mcp_remote_agent_cannot_turn_computer_use_on_before_any_approval() {
    let mesh = McpMesh::new().await;
    let (_full_tid, full_token) = mesh.start_thread("full", RuntimeMode::FullAccess).await;
    let (gated_tid, gated_token) = mesh
        .start_thread("gated", RuntimeMode::ApprovalRequired)
        .await;
    let b_enabled = || {
        WsHost::watch_settings(&mesh.b.host)
            .borrow()
            .computer_use_enabled
    };

    // An agent may turn computer use off on Mac B.
    let off = goat_call(
        &mesh.mcp_url,
        &full_token,
        "environment.settings_update",
        json!({
            "host": "device-b",
            "patch": { "computerUseEnabled": false },
            "clientRequestId": "cu-off-b"
        }),
    )
    .await;
    assert_eq!(off["status"], "ok", "{off}");
    assert!(!b_enabled(), "Mac B must be off");

    for (token, key) in [
        (&gated_token, "cu-on-b-gated"),
        (&full_token, "cu-on-b-full"),
    ] {
        let on = goat_call(
            &mesh.mcp_url,
            token,
            "environment.settings_update",
            json!({
                "host": "device-b",
                "patch": { "computerUseEnabled": true },
                "clientRequestId": key
            }),
        )
        .await;
        assert_eq!(on["status"], "error", "{key}: {on}");
        assert_eq!(
            on["error"]["reason"], "setting_person_only_enable",
            "{key}: {on}"
        );
        assert!(
            on.get("handoff").is_none(),
            "{key}: no approval handoff: {on}"
        );
        assert!(!b_enabled(), "{key}: Mac B must stay off");
    }

    let approvals: Vec<RequestOpened> = mesh
        .a
        .host
        .store()
        .read_after(&gated_tid, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::RequestOpened(opened) if opened.kind == RequestKind::Approval => Some(opened),
            _ => None,
        })
        .collect();
    assert!(
        approvals.is_empty(),
        "no approval card before the refusal: {approvals:?}"
    );
    assert!(
        WsHost::watch_settings(&mesh.a.host)
            .borrow()
            .computer_use_enabled,
        "Mac A stays as it was"
    );

    mesh.close().await;
}

#[tokio::test]
async fn mcp_remote_providers_list_diagnose_addable_update_default_and_check() {
    let mesh = McpMesh::new().await;
    let (_tid, token) = mesh.start_thread("prov", RuntimeMode::FullAccess).await;

    const SECRET_CANARY: &str = "sk-remote-mcp-canary-secret-999";
    mesh.b
        .codex
        .set_probe_for("codex-b", Ok(sample_probe("2.5.0-b", "gpt-b-second")));
    mesh.b
        .host
        .command(ClientFrame::SetProviderInstance {
            req_id: "add-b".into(),
            client_request_id: "add-b".into(),
            create_only: false,
            machine: None,
            instance_id: ProviderInstanceId::new("codex-b"),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: Some("Remote Account B".into()),
            config: Default::default(),
            environment: vec![ProviderEnvironmentPatch {
                name: "REMOTE_KEY".into(),
                value: Some(SECRET_CANARY.into()),
                sensitive: Some(true),
            }],
        })
        .await
        .unwrap();
    mesh.b
        .host
        .command(ClientFrame::RefreshProviders {
            cwd: None,
            req_id: "ref-b-init".into(),
            client_request_id: "ref-b-init".into(),
            instance_id: Some(ProviderInstanceId::new("codex-b")),
            refresh_models: Some(true),
            machine: None,
        })
        .await
        .unwrap();

    // 1. provider.list on Mac B returns Mac B's instances/models and never leaks secrets.
    let list_b = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.list",
        json!({ "host": "device-b" }),
    )
    .await;
    assert_eq!(list_b["status"], "ok", "{list_b}");
    assert!(!list_b.to_string().contains(SECRET_CANARY));
    assert_eq!(list_b["value"]["machine"]["nodeId"], "device-b", "{list_b}");
    let providers = list_b["value"]["providers"].as_array().unwrap();
    assert!(
        providers
            .iter()
            .any(|p| p["providerInstanceId"] == "codex-b"),
        "remote provider.list must include codex-b: {list_b}"
    );

    // 2. provider.diagnose on Mac B
    let diag_b = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.diagnose",
        json!({ "host": "device-b", "instanceId": "codex-b" }),
    )
    .await;
    assert_eq!(diag_b["status"], "ok", "{diag_b}");
    assert!(!diag_b.to_string().contains(SECRET_CANARY));
    assert_eq!(diag_b["value"]["machine"]["nodeId"], "device-b");
    assert_eq!(diag_b["value"]["diagnoses"][0]["instanceId"], "codex-b");
    assert_eq!(diag_b["value"]["diagnoses"][0]["ready"], true);

    // 3. provider.addable_list on Mac B reports environmentId = device-b
    let addable_b = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.addable_list",
        json!({ "host": "device-b" }),
    )
    .await;
    assert_eq!(addable_b["status"], "ok", "{addable_b}");
    assert_eq!(
        addable_b["value"]["environmentId"], "device-b",
        "{addable_b}"
    );
    assert!(!addable_b.to_string().contains(SECRET_CANARY));

    // 4. provider.set_enabled disables codex-b on Mac B only.
    let dis = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.set_enabled",
        json!({
            "host": "device-b",
            "instanceId": "codex-b",
            "enabled": false,
            "clientRequestId": "dis-b-1"
        }),
    )
    .await;
    assert_eq!(dis["status"], "ok", "{dis}");
    let b_after_dis = mesh.b.host.current_providers().unwrap();
    assert!(
        !b_after_dis
            .iter()
            .find(|p| p.instance_id.as_str() == "codex-b")
            .unwrap()
            .enabled
    );

    // 5. provider.update re-enables codex-b and sets codeMode = off on Mac B (rejects binaryPath).
    let bad_upd = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.update",
        json!({
            "host": "device-b",
            "instanceId": "codex-b",
            "binaryPath": "/tmp/evil",
            "clientRequestId": "evil-bin-1"
        }),
    )
    .await;
    assert_eq!(
        bad_upd["status"], "error",
        "binaryPath must stay person-only: {bad_upd}"
    );

    let upd = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.update",
        json!({
            "host": "device-b",
            "instanceId": "codex-b",
            "enabled": true,
            "codeMode": "off",
            "clientRequestId": "upd-b-1"
        }),
    )
    .await;
    assert_eq!(upd["status"], "ok", "{upd}");
    assert_eq!(upd["value"]["codeMode"], "off");
    assert_eq!(upd["value"]["enabled"], true);

    // 6. provider.set_default updates textGenerationModelSelection on Mac B only.
    let def = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.set_default",
        json!({
            "host": "device-b",
            "instanceId": "codex-b",
            "model": "gpt-b-second",
            "clientRequestId": "def-b-1"
        }),
    )
    .await;
    assert_eq!(def["status"], "ok", "{def}");
    let b_sel = WsHost::watch_settings(&mesh.b.host)
        .borrow()
        .text_generation_model_selection
        .clone();
    assert_eq!(b_sel.instance_id.as_str(), "codex-b");
    assert_eq!(b_sel.model, "gpt-b-second");
    assert_ne!(
        WsHost::watch_settings(&mesh.a.host)
            .borrow()
            .text_generation_model_selection
            .instance_id
            .as_str(),
        "codex-b"
    );

    // 7. provider.check refreshes codex-b on Mac B.
    mesh.b
        .codex
        .set_probe_for("codex-b", Ok(sample_probe("3.0.0-b", "gpt-b-second")));
    let chk = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.check",
        json!({
            "host": "device-b",
            "instanceId": "codex-b",
            "clientRequestId": "chk-b-1"
        }),
    )
    .await;
    assert_eq!(chk["status"], "ok", "{chk}");
    assert_eq!(chk["value"]["machine"]["nodeId"], "device-b");
    assert_eq!(chk["value"]["providers"][0]["instanceId"], "codex-b");

    mesh.close().await;
}

struct OutdatedOrDropDialer {
    drop_after_receive: bool,
}

#[async_trait]
impl PeerDialer for OutdatedOrDropDialer {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        if host != "device-b" {
            return Err(RemoteDialError::UnknownPeer(host.to_owned()));
        }
        let drop_after_receive = self.drop_after_receive;
        let (client, server) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let Ok(mut ws) = tokio_tungstenite::accept_async(server).await else {
                return;
            };
            let caps = if drop_after_receive {
                vec![
                    "cards".into(),
                    MESH_CAP_REMOTE_DISPATCH.into(),
                    MESH_CAP_UI_REMOTE_SETTINGS.into(),
                ]
            } else {
                vec!["cards".into(), MESH_CAP_REMOTE_DISPATCH.into()]
            };
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: caps,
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
            if drop_after_receive {
                let _ = ws.next().await;
            } else {
                while ws.next().await.is_some() {}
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
async fn mcp_remote_settings_failure_modes_worker_offline_outdated_and_unknown_outcome() {
    let mesh = McpMesh::new().await;
    let (_tid, token) = mesh.start_thread("fail", RuntimeMode::FullAccess).await;

    // 1. PeerRole::Worker denied fail-closed on Mac B (cannot read or mutate Mac B).
    mesh.access.set_member_role("node-a", PeerRole::Worker);
    let denied = goat_call(
        &mesh.mcp_url,
        &token,
        "environment.settings_read",
        json!({ "host": "device-b" }),
    )
    .await;
    assert_eq!(denied["status"], "error", "{denied}");
    assert!(
        matches!(
            denied["error"]["code"].as_str(),
            Some("permission_denied" | "unavailable")
        ),
        "PeerRole::Worker must fail closed on Mac B: {denied}"
    );
    assert!(!denied.to_string().contains("computerUseEnabled"));
    let denied_write = goat_call(
        &mesh.mcp_url,
        &token,
        "environment.settings_update",
        json!({
            "host": "device-b",
            "patch": { "computerUseEnabled": false },
            "clientRequestId": "worker-denied-write"
        }),
    )
    .await;
    assert_eq!(denied_write["status"], "error", "{denied_write}");
    assert!(
        WsHost::watch_settings(&mesh.b.host)
            .borrow()
            .computer_use_enabled,
        "Worker write must never modify Mac B"
    );
    mesh.access.set_member_role("node-a", PeerRole::Peer);

    // 2. Offline peer returns retryable peer_unreachable and releases clientRequestId so retry succeeds.
    mesh.dialer
        .online
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let offline = goat_call(
        &mesh.mcp_url,
        &token,
        "environment.settings_update",
        json!({
            "host": "device-b",
            "patch": { "computerUseEnabled": false },
            "clientRequestId": "retry-after-offline-key"
        }),
    )
    .await;
    assert_eq!(offline["status"], "error", "{offline}");
    assert_eq!(offline["error"]["reason"], "peer_unreachable", "{offline}");
    mesh.dialer
        .online
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let retried = goat_call(
        &mesh.mcp_url,
        &token,
        "environment.settings_update",
        json!({
            "host": "device-b",
            "patch": { "computerUseEnabled": false },
            "clientRequestId": "retry-after-offline-key"
        }),
    )
    .await;
    assert_eq!(
        retried["status"], "ok",
        "retrying the same clientRequestId after pre-send peer_unreachable must succeed: {retried}"
    );

    // 3. Outdated peer lacking ui_remote_settings/1 returns remote_outdated before sending.
    mesh.a.host.set_peer_dialer(Arc::new(OutdatedOrDropDialer {
        drop_after_receive: false,
    }));
    let outdated = goat_call(
        &mesh.mcp_url,
        &token,
        "environment.settings_update",
        json!({
            "host": "device-b",
            "patch": { "computerUseEnabled": false },
            "clientRequestId": "outdated-key-1"
        }),
    )
    .await;
    assert_eq!(outdated["status"], "error", "{outdated}");
    assert_eq!(outdated["error"]["reason"], "remote_outdated", "{outdated}");

    // 4. Mid-flight socket drop during mutating write returns unknown_outcome and keeps key locked.
    mesh.a.host.set_peer_dialer(Arc::new(OutdatedOrDropDialer {
        drop_after_receive: true,
    }));
    let dropped = goat_call(
        &mesh.mcp_url,
        &token,
        "environment.settings_update",
        json!({
            "host": "device-b",
            "patch": { "computerUseEnabled": false },
            "clientRequestId": "dropped-key-1"
        }),
    )
    .await;
    assert_eq!(dropped["status"], "error", "{dropped}");
    assert_eq!(dropped["error"]["reason"], "unknown_outcome", "{dropped}");
    let replay = goat_call(
        &mesh.mcp_url,
        &token,
        "environment.settings_update",
        json!({
            "host": "device-b",
            "patch": { "computerUseEnabled": false },
            "clientRequestId": "dropped-key-1"
        }),
    )
    .await;
    assert_eq!(replay["status"], "error", "{replay}");
    assert_eq!(replay["error"]["reason"], "outcome_unknown", "{replay}");

    mesh.close().await;
}

#[tokio::test]
async fn mcp_remote_redacts_remote_only_secrets_in_metadata_and_settings() {
    let mesh = McpMesh::new().await;
    let (_tid, token) = mesh
        .start_thread("redact-remote", RuntimeMode::FullAccess)
        .await;

    // A secret stored ONLY on Mac B (never known to Mac A) and embedded inside Mac B's
    // provider probe metadata, displayName, model/option descriptors, and HostSettings text.
    const REMOTE_ONLY_SECRET: &str = "remoteOnlyTokenCanary778899";

    let leaky_probe: ProviderProbeResult = serde_json::from_value(json!({
        "installed": true,
        "version": format!("2.9.0-{REMOTE_ONLY_SECRET}"),
        "status": "ready",
        "message": format!("probe leaked {REMOTE_ONLY_SECRET}"),
        "auth": {
            "status": "authenticated",
            "type": "chatgpt",
            "label": format!("acct-{REMOTE_ONLY_SECRET}")
        },
        "models": [
            {
                "slug": format!("secret-slug-{REMOTE_ONLY_SECRET}"),
                "name": "Should Be Dropped",
                "isCustom": false,
                "isDefault": false,
                "capabilities": null
            },
            {
                "slug": "gpt-b-safe",
                "name": format!("Safe Model ({REMOTE_ONLY_SECRET})"),
                "subProvider": format!("sub-{REMOTE_ONLY_SECRET}"),
                "isCustom": false,
                "isDefault": true,
                "capabilities": {
                    "optionDescriptors": [
                        {
                            "type": "select",
                            "id": "reasoningEffort",
                            "label": format!("Effort ({REMOTE_ONLY_SECRET})"),
                            "options": [
                                {
                                    "id": "high",
                                    "label": format!("High {REMOTE_ONLY_SECRET}")
                                },
                                {
                                    "id": format!("bad-{REMOTE_ONLY_SECRET}"),
                                    "label": "Bad Choice"
                                }
                            ]
                        },
                        {
                            "type": "boolean",
                            "id": format!("flag-{REMOTE_ONLY_SECRET}"),
                            "label": "Dropped Option"
                        }
                    ]
                }
            }
        ],
        "checkedAt": "2026-12-04T00:00:00Z"
    }))
    .unwrap();
    mesh.b.codex.set_probe_for("codex-b", Ok(leaky_probe));
    // Also inject the remote-only secret into capabilities.sessions.followUp.reason (returned by provider.list).
    let mut leaky_caps = mesh.b.codex.capabilities();
    leaky_caps.sessions.follow_up = goat2_contracts::FollowUpSupport {
        supported: false,
        reason: Some(format!("Follow-up disabled ({REMOTE_ONLY_SECRET})")),
    };
    mesh.b.codex.set_capabilities(leaky_caps);

    // Store REMOTE_ONLY_SECRET ONLY on Mac B's provider secrets and embed it in displayName.
    mesh.b
        .host
        .command(ClientFrame::SetProviderInstance {
            req_id: "add-secret-b".into(),
            client_request_id: "add-secret-b".into(),
            create_only: false,
            machine: None,
            instance_id: ProviderInstanceId::new("codex-b"),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: Some(format!("Remote Display {REMOTE_ONLY_SECRET}")),
            config: Default::default(),
            environment: vec![ProviderEnvironmentPatch {
                name: "REMOTE_ONLY_API_KEY".into(),
                value: Some(REMOTE_ONLY_SECRET.into()),
                sensitive: Some(true),
            }],
        })
        .await
        .unwrap();
    mesh.b
        .host
        .command(ClientFrame::RefreshProviders {
            cwd: None,
            req_id: "ref-secret-b".into(),
            client_request_id: "ref-secret-b".into(),
            instance_id: Some(ProviderInstanceId::new("codex-b")),
            refresh_models: Some(true),
            machine: None,
        })
        .await
        .unwrap();
    // Also embed REMOTE_ONLY_SECRET inside Mac B's threadTitleInstructions setting.
    mesh.b
        .host
        .command(ClientFrame::UpdateSettings {
            github_account_choices: None,
            github_account_choice_patch: None,
            pull_request_watch_policy: None,
            req_id: "set-title-b".into(),
            client_request_id: "set-title-b".into(),
            provider_order: None,
            set_model_favorites: None,
            allowed_model_providers: None,
            driver_default_accounts: None,
            provider_account_order: None,
            paused_accounts: None,
            automatic_account_switching: None,
            exclude_api_keys_from_auto_switch: None,
            codex_allow_extra_credits: None,
            running_session_switch_policy: None,
            claude_oauth_usage_checks: None,
            remote_live_access: None,
            notifications: None,
            machine: None,
            goat_bot_alerts: None,
            proactive_bot: None,
            storage_cleanup: None,
            worktree_cleanup: None,
            snooze_presets: None,
            snooze_limited_threads: None,
            auto_resume_limited_threads: None,
            sidebar_auto_settle_on_merge: None,
            sidebar_auto_settle_keep_pull_requests: None,
            keep_awake_while_agents_work: None,
            keep_awake_display: None,
            artifact_storage_limit_gib: None,
            project_server_idle_minutes: None,
            project_server_max_per_project: None,
            project_server_max_global: None,
            project_server_memory_cap_mib: None,
            hub_standby_replication: None,
            hub_standby_machines: None,
            lan_connections: None,
            public_webhook_base_url: None,
            direct_mode: None,
            automatic_runtime_updates: None,
            automatic_server_updates: None,
            automatic_update_window: None,
            computer_use_enabled: None,
            cua_strict_input_guards: None,
            enable_computer_screen_capture: None,
            final_confirm: None,
            vault_fence_enabled: None,
            enforce_workspace_transfer_in_full_access: None,
            default_execution_machine: None,
            prompt_suggestions: None,
            enable_agent_browser_access: None,
            blocked_browser_hosts: None,
            browser_capture_redaction: None,
            show_agent_cursor: None,
            cursor_name_label: None,
            cursor_window_border: None,
            new_worktrees_start_from_origin: None,
            text_generation_model_selection: None,
            source_control_writing_style: None,
            source_control_custom_instructions: None,
            follow_change_request_templates: None,
            thread_title_instructions: Some(format!("Prefix with {REMOTE_ONLY_SECRET}")),
            disabled_global_skills: None,
            agent_tool_listing: None,
            enable_agent_theme_writes: None,
            mcp_lazy_start_servers: None,
            mcp_eager_servers: None,
            disabled_built_in_skills: None,
            memory_enabled: None,
            memory_sync_enabled: None,
            memory_episodic_retention: None,
            memory_dream_enabled: None,
            memory_dream_require_l1_approval: None,
            memory_dream_model: None,
            memory_dream_authorized_providers: None,
            memory_semantic_enabled: None,
            automatic_git_fetch_interval: None,
        })
        .await
        .unwrap();

    for (path, args) in [
        (
            "environment.settings_read",
            json!({ "host": "device-b", "keys": ["threadTitleInstructions"] }),
        ),
        ("provider.list", json!({ "host": "device-b" })),
        (
            "provider.diagnose",
            json!({ "host": "device-b", "instanceId": "codex-b" }),
        ),
        ("provider.addable_list", json!({ "host": "device-b" })),
        (
            "provider.check",
            json!({
                "host": "device-b",
                "instanceId": "codex-b",
                "clientRequestId": "redact-check-1"
            }),
        ),
    ] {
        let res = goat_call(&mesh.mcp_url, &token, path, args).await;
        assert_eq!(res["status"], "ok", "{path}: {res}");
        let raw = res.to_string();
        assert!(
            !raw.contains(REMOTE_ONLY_SECRET),
            "{path} leaked remote-only secret in metadata: {raw}"
        );
    }

    // Verify safe model remained while secret-embedding model slug & option were filtered.
    let list = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.list",
        json!({ "host": "device-b" }),
    )
    .await;
    let codex_b = list["value"]["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["providerInstanceId"] == "codex-b")
        .expect("codex-b must still be present");
    let models = codex_b["models"].as_array().unwrap();
    assert_eq!(
        models.len(),
        1,
        "secret-slug model must be dropped: {models:?}"
    );
    assert_eq!(models[0]["id"], "gpt-b-safe");

    // Verify provider writes (set_enabled, update, set_default) NEVER overwrite Mac B's
    // authoritative displayName with the redacted snapshot value!
    let expected_display = Some(format!("Remote Display {REMOTE_ONLY_SECRET}"));
    let set_en = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.set_enabled",
        json!({
            "host": "device-b",
            "instanceId": "codex-b",
            "enabled": false,
            "clientRequestId": "preserve-disp-1"
        }),
    )
    .await;
    assert_eq!(set_en["status"], "ok", "{set_en}");
    assert_eq!(
        WsHost::current_providers(&mesh.b.host)
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find(|p| p.instance_id.as_str() == "codex-b")
            .and_then(|p| p.display_name.clone()),
        expected_display,
        "provider.set_enabled must preserve Mac B's original displayName"
    );

    let upd = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.update",
        json!({
            "host": "device-b",
            "instanceId": "codex-b",
            "codeMode": "off",
            "clientRequestId": "preserve-disp-2"
        }),
    )
    .await;
    assert_eq!(upd["status"], "ok", "{upd}");
    assert_eq!(
        WsHost::current_providers(&mesh.b.host)
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find(|p| p.instance_id.as_str() == "codex-b")
            .and_then(|p| p.display_name.clone()),
        expected_display,
        "provider.update must preserve Mac B's original displayName"
    );

    let set_def = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.set_default",
        json!({
            "host": "device-b",
            "instanceId": "codex-b",
            "model": "gpt-b-safe",
            "clientRequestId": "preserve-disp-3"
        }),
    )
    .await;
    assert_eq!(set_def["status"], "ok", "{set_def}");
    assert_eq!(
        WsHost::current_providers(&mesh.b.host)
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find(|p| p.instance_id.as_str() == "codex-b")
            .and_then(|p| p.display_name.clone()),
        expected_display,
        "provider.set_default must preserve Mac B's original displayName"
    );

    mesh.close().await;
}

#[tokio::test]
async fn mcp_remote_set_default_preserves_key_and_discloses_partial_enable_on_failure() {
    let mesh = McpMesh::new().await;
    let (_tid, token) = mesh
        .start_thread("partial-default", RuntimeMode::FullAccess)
        .await;

    // 1. Create a disabled provider on Mac B. Dialer will succeed for fetch (dial #1) and enable
    // (dial #2), then fail on dial #3 (update_settings). The outer clientRequestId MUST NOT be
    // released even though dial #3 failed pre-send, and the error must disclose partial enable.
    mesh.b
        .codex
        .set_probe_for("codex-part", Ok(sample_probe("2.5.0", "gpt-part")));
    mesh.b
        .host
        .command(ClientFrame::SetProviderInstance {
            req_id: "add-part".into(),
            client_request_id: "add-part".into(),
            create_only: false,
            machine: None,
            instance_id: ProviderInstanceId::new("codex-part"),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: false,
            display_name: Some("Partial Test".into()),
            config: Default::default(),
            environment: Vec::new(),
        })
        .await
        .unwrap();

    mesh.dialer
        .dials
        .store(0, std::sync::atomic::Ordering::SeqCst);
    mesh.dialer
        .fail_from_dial
        .store(3, std::sync::atomic::Ordering::SeqCst);

    let failed = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.set_default",
        json!({
            "host": "device-b",
            "instanceId": "codex-part",
            "model": "gpt-part",
            "clientRequestId": "partial-key-1"
        }),
    )
    .await;
    assert_eq!(failed["status"], "error", "{failed}");
    assert_ne!(
        failed["error"]["reason"], "peer_unreachable",
        "must not return nothing-ran peer_unreachable after enable succeeded: {failed}"
    );
    assert_eq!(
        failed["error"]["details"]["partialSideEffect"], true,
        "error must disclose partialSideEffect: {failed}"
    );
    assert_eq!(
        failed["error"]["details"]["enabledApplied"], true,
        "error must disclose enabledApplied: {failed}"
    );
    assert_eq!(
        failed["error"]["details"]["defaultUpdated"], false,
        "error must disclose defaultUpdated=false: {failed}"
    );
    // Confirm enable actually took effect on Mac B.
    let enabled_on_b = WsHost::current_providers(&mesh.b.host)
        .as_deref()
        .unwrap_or_default()
        .iter()
        .find(|p| p.instance_id.as_str() == "codex-part")
        .map(|p| p.enabled);
    assert_eq!(enabled_on_b, Some(true));

    // Re-enable dialer and attempt to reuse partial-key-1 with DIFFERENT arguments/host:
    // MUST fail with idempotency_mismatch (outer key must NOT have been released!).
    mesh.dialer
        .fail_from_dial
        .store(0, std::sync::atomic::Ordering::SeqCst);
    let reused_diff = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.set_default",
        json!({
            "host": "local",
            "instanceId": "codex",
            "model": "gpt-a-model",
            "clientRequestId": "partial-key-1"
        }),
    )
    .await;
    assert_eq!(reused_diff["status"], "error", "{reused_diff}");
    assert_eq!(
        reused_diff["error"]["reason"], "idempotency_mismatch",
        "outer key must stay locked after partial enable: {reused_diff}"
    );

    // 2. Disabled provider with no cached models where the post-enable refresh dial fails:
    // must also preserve outer key and disclose partial enable (not release as peer_unreachable).
    let empty_probe: ProviderProbeResult = serde_json::from_value(json!({
        "installed": true,
        "version": "2.5.0",
        "status": "ready",
        "auth": { "status": "authenticated", "type": "chatgpt" },
        "models": [],
        "checkedAt": "2026-12-04T00:00:00Z"
    }))
    .unwrap();
    mesh.b
        .codex
        .set_probe_for("codex-refresh-drop", Ok(empty_probe.clone()));
    mesh.b
        .host
        .command(ClientFrame::SetProviderInstance {
            req_id: "add-ref-drop".into(),
            client_request_id: "add-ref-drop".into(),
            create_only: false,
            machine: None,
            instance_id: ProviderInstanceId::new("codex-refresh-drop"),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: false,
            display_name: None,
            config: Default::default(),
            environment: Vec::new(),
        })
        .await
        .unwrap();
    mesh.dialer
        .dials
        .store(0, std::sync::atomic::Ordering::SeqCst);
    mesh.dialer
        .fail_from_dial
        .store(3, std::sync::atomic::Ordering::SeqCst);
    let refresh_drop = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.set_default",
        json!({
            "host": "device-b",
            "instanceId": "codex-refresh-drop",
            "clientRequestId": "partial-refresh-drop-key"
        }),
    )
    .await;
    assert_eq!(refresh_drop["status"], "error", "{refresh_drop}");
    assert_ne!(refresh_drop["error"]["reason"], "peer_unreachable");
    assert_eq!(refresh_drop["error"]["details"]["partialSideEffect"], true);
    assert_eq!(refresh_drop["error"]["details"]["enabledApplied"], true);
    assert_eq!(refresh_drop["error"]["details"]["defaultUpdated"], false);
    mesh.dialer
        .fail_from_dial
        .store(0, std::sync::atomic::Ordering::SeqCst);
    let reuse_refresh_key = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.set_default",
        json!({
            "host": "local",
            "instanceId": "codex",
            "model": "gpt-a-model",
            "clientRequestId": "partial-refresh-drop-key"
        }),
    )
    .await;
    assert_eq!(
        reuse_refresh_key["error"]["reason"], "idempotency_mismatch",
        "key must stay locked after post-enable refresh dial failure: {reuse_refresh_key}"
    );

    // 3. Disabled provider with ZERO discovered models: model_required after enable must disclose
    // partial side effect and keep the outer key locked.
    mesh.b.codex.set_probe_for("codex-empty", Ok(empty_probe));
    mesh.b
        .host
        .command(ClientFrame::SetProviderInstance {
            req_id: "add-empty".into(),
            client_request_id: "add-empty".into(),
            create_only: false,
            machine: None,
            instance_id: ProviderInstanceId::new("codex-empty"),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: false,
            display_name: None,
            config: Default::default(),
            environment: Vec::new(),
        })
        .await
        .unwrap();

    let no_model = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.set_default",
        json!({
            "host": "device-b",
            "instanceId": "codex-empty",
            "clientRequestId": "partial-key-2"
        }),
    )
    .await;
    assert_eq!(no_model["status"], "error", "{no_model}");
    assert_eq!(no_model["error"]["reason"], "model_required", "{no_model}");
    assert_eq!(
        no_model["error"]["details"]["partialSideEffect"], true,
        "model_required after enable must disclose partial side effect: {no_model}"
    );
    assert_eq!(no_model["error"]["details"]["enabledApplied"], true);

    // 3. Already-enabled provider with zero discovered models: no enable write needed, so
    // model_required has NO partialSideEffect.
    let no_model_already_enabled = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.set_default",
        json!({
            "host": "device-b",
            "instanceId": "codex-empty",
            "clientRequestId": "clean-key-3"
        }),
    )
    .await;
    assert_eq!(
        no_model_already_enabled["status"], "error",
        "{no_model_already_enabled}"
    );
    assert_eq!(
        no_model_already_enabled["error"]["reason"],
        "model_required"
    );
    assert!(
        no_model_already_enabled["error"]["details"].is_null(),
        "already-enabled provider should fail before any mutation: {no_model_already_enabled}"
    );

    // 4. Disabled provider where enable succeeds (dial #2) and final UpdateSettings drops
    // mid-flight (dial #3 -> unknown_outcome): defaultUpdated MUST be "unknown" (not false).
    mesh.b
        .codex
        .set_probe_for("codex-drop-upd", Ok(sample_probe("2.5.0", "gpt-drop-upd")));
    mesh.b
        .host
        .command(ClientFrame::SetProviderInstance {
            req_id: "add-drop-upd".into(),
            client_request_id: "add-drop-upd".into(),
            create_only: false,
            machine: None,
            instance_id: ProviderInstanceId::new("codex-drop-upd"),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: false,
            display_name: None,
            config: Default::default(),
            environment: Vec::new(),
        })
        .await
        .unwrap();
    mesh.dialer
        .dials
        .store(0, std::sync::atomic::Ordering::SeqCst);
    mesh.dialer
        .drop_after_receive_dial
        .store(3, std::sync::atomic::Ordering::SeqCst);
    let drop_upd = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.set_default",
        json!({
            "host": "device-b",
            "instanceId": "codex-drop-upd",
            "model": "gpt-drop-upd",
            "clientRequestId": "partial-unknown-default-key"
        }),
    )
    .await;
    mesh.dialer
        .drop_after_receive_dial
        .store(0, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(drop_upd["status"], "error", "{drop_upd}");
    assert_eq!(drop_upd["error"]["reason"], "unknown_outcome", "{drop_upd}");
    assert_eq!(drop_upd["error"]["details"]["partialSideEffect"], true);
    assert_eq!(drop_upd["error"]["details"]["enabledApplied"], true);
    assert_eq!(
        drop_upd["error"]["details"]["defaultUpdated"], "unknown",
        "mid-flight drop on final UpdateSettings must report defaultUpdated=\"unknown\": {drop_upd}"
    );
    let reuse_unknown_key = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.set_default",
        json!({
            "host": "local",
            "instanceId": "codex",
            "model": "gpt-a-model",
            "clientRequestId": "partial-unknown-default-key"
        }),
    )
    .await;
    assert_eq!(
        reuse_unknown_key["error"]["reason"], "idempotency_mismatch",
        "key must stay locked after unknown_outcome on final UpdateSettings: {reuse_unknown_key}"
    );

    mesh.close().await;
}

#[tokio::test]
async fn mcp_remote_resolve_target_rejects_local_remote_name_collision() {
    let mesh = McpMesh::new_custom("Shared Studio", "Shared Studio", &[], &[]).await;
    let (_tid, token) = mesh.start_thread("collide", RuntimeMode::FullAccess).await;

    let read_ambig = goat_call(
        &mesh.mcp_url,
        &token,
        "environment.settings_read",
        json!({ "host": "Shared Studio" }),
    )
    .await;
    assert_eq!(read_ambig["status"], "error", "{read_ambig}");
    assert_eq!(
        read_ambig["error"]["reason"], "ambiguous_host",
        "matching local and remote display names must fail closed as ambiguous_host: {read_ambig}"
    );

    let write_ambig = goat_call(
        &mesh.mcp_url,
        &token,
        "environment.settings_update",
        json!({
            "host": "Shared Studio",
            "patch": { "newWorktreesStartFromOrigin": false },
            "clientRequestId": "ambig-write-1"
        }),
    )
    .await;
    assert_eq!(write_ambig["status"], "error", "{write_ambig}");
    assert_eq!(
        write_ambig["error"]["reason"], "ambiguous_host",
        "{write_ambig}"
    );
    // Neither host was mutated.
    assert!(
        WsHost::watch_settings(&mesh.a.host)
            .borrow()
            .new_worktrees_start_from_origin
    );
    assert!(
        WsHost::watch_settings(&mesh.b.host)
            .borrow()
            .new_worktrees_start_from_origin
    );

    // Explicit device IDs and "local" remain unambiguous.
    let read_local = goat_call(
        &mesh.mcp_url,
        &token,
        "environment.settings_read",
        json!({ "host": "device-a", "keys": ["newWorktreesStartFromOrigin"] }),
    )
    .await;
    assert_eq!(read_local["status"], "ok", "{read_local}");
    let read_remote = goat_call(
        &mesh.mcp_url,
        &token,
        "environment.settings_read",
        json!({ "host": "device-b", "keys": ["newWorktreesStartFromOrigin"] }),
    )
    .await;
    assert_eq!(read_remote["status"], "ok", "{read_remote}");
    assert_eq!(read_remote["value"]["machine"]["nodeId"], "device-b");

    mesh.close().await;
}

#[tokio::test]
async fn mcp_remote_addable_list_uses_target_host_drivers_not_local() {
    // Mac A has codex + grok; Mac B has ONLY codex.
    let mesh = McpMesh::new_custom("Mac A", "Mac B", &["grok"], &[]).await;
    let (_tid, token) = mesh
        .start_thread("addable-diff", RuntimeMode::FullAccess)
        .await;

    let addable_local = goat_call(&mesh.mcp_url, &token, "provider.addable_list", json!({})).await;
    assert_eq!(addable_local["status"], "ok", "{addable_local}");
    let local_drivers: Vec<&str> = addable_local["value"]["drivers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["driver"].as_str())
        .collect();
    assert!(
        local_drivers.contains(&"grok"),
        "local addable_list must include local grok driver: {local_drivers:?}"
    );

    let addable_remote = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.addable_list",
        json!({ "host": "device-b" }),
    )
    .await;
    assert_eq!(addable_remote["status"], "ok", "{addable_remote}");
    let remote_drivers: Vec<&str> = addable_remote["value"]["drivers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["driver"].as_str())
        .collect();
    assert!(
        remote_drivers.contains(&"codex"),
        "remote addable_list must include remote codex driver: {remote_drivers:?}"
    );
    assert!(
        !remote_drivers.contains(&"grok"),
        "remote addable_list must NOT leak local-only grok driver: {remote_drivers:?}"
    );

    mesh.close().await;
}

#[tokio::test]
async fn mcp_remote_and_local_provider_lifecycle_end_to_end() {
    let mesh = McpMesh::new().await;
    let (_tid, token) = mesh
        .start_thread("provider-lifecycle-e2e", RuntimeMode::FullAccess)
        .await;

    // 1. provider.add rejects plaintext secret fields at schema level (additionalProperties: false).
    let bad_add = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.add",
        json!({
            "host": "device-b",
            "instanceId": "codex-evil",
            "driver": "codex",
            "apiKey": "sk-never-allowed",
            "clientRequestId": "add-bad-1"
        }),
    )
    .await;
    assert_eq!(bad_add["status"], "error", "{bad_add}");

    // 2. provider.add creates an isolated multi-account instance on remote Mac B.
    let added = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.add",
        json!({
            "host": "device-b",
            "instanceId": "codex-2",
            "driver": "codex",
            "displayName": "Codex Secondary",
            "clientRequestId": "add-b-2"
        }),
    )
    .await;
    assert_eq!(added["status"], "ok", "{added}");
    assert_eq!(added["value"]["machine"]["nodeId"], "device-b");
    assert_eq!(added["value"]["instanceId"], "codex-2");
    assert_eq!(added["value"]["isolatedHome"], true);

    // 3. provider.add refuses overwriting an existing instanceId.
    let dup = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.add",
        json!({
            "host": "device-b",
            "instanceId": "codex-2",
            "driver": "codex",
            "clientRequestId": "add-b-dup"
        }),
    )
    .await;
    assert_eq!(dup["status"], "error", "{dup}");
    assert_eq!(dup["error"]["reason"], "already_exists", "{dup}");

    // Neither an id nor a name is needed: the next free slot of that machine is used and answered.
    let unnamed = json!({"host": "device-b", "driver": "codex", "clientRequestId": "add-b-next"});
    let next = goat_call(&mesh.mcp_url, &token, "provider.add", unnamed.clone()).await;
    assert_eq!(next["status"], "ok", "{next}");
    assert_eq!(next["value"]["instanceId"], "codex-3");
    assert_eq!(next["value"]["displayName"], Value::Null);
    // The same request again is the same account.
    let again = goat_call(&mesh.mcp_url, &token, "provider.add", unnamed).await;
    assert_eq!(again["value"]["instanceId"], "codex-3", "{again}");
    // The first one of this machine.
    let here = json!({"driver": "codex", "clientRequestId": "add-a-next"});
    let here = goat_call(&mesh.mcp_url, &token, "provider.add", here).await;
    assert_eq!(here["value"]["instanceId"], "codex-2", "{here}");
    // Two agents that add at the same moment read the same list and still get an account each.
    let (_, other) = mesh
        .start_thread("provider-lifecycle-other", RuntimeMode::FullAccess)
        .await;
    let add = |key: &str| json!({"host": "device-b", "driver": "codex", "displayName": key, "clientRequestId": key});
    let (one, two) = tokio::join!(
        goat_call(&mesh.mcp_url, &token, "provider.add", add("race-one")),
        goat_call(&mesh.mcp_url, &other, "provider.add", add("race-two")),
    );
    let mut ids = [&one, &two].map(|added| {
        added["value"]["instanceId"]
            .as_str()
            .unwrap_or_else(|| panic!("{added}"))
            .to_owned()
    });
    ids.sort();
    assert_eq!(ids, ["codex-4", "codex-5"]);
    // Registry agents are separate programs, so an id is asked for.
    let agent =
        json!({"driver": "acpRegistry", "acpAgentId": "goose", "clientRequestId": "add-agent"});
    let agent = goat_call(&mesh.mcp_url, &token, "provider.add", agent).await;
    assert_eq!(agent["status"], "error", "{agent}");

    // 4. provider.install status works locally and on remote Mac B.
    let inst_status = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.install",
        json!({
            "host": "device-b",
            "instanceId": "codex-2",
            "action": "status",
            "clientRequestId": "inst-status-1"
        }),
    )
    .await;
    assert_eq!(inst_status["status"], "ok", "{inst_status}");
    assert_eq!(inst_status["value"]["instanceId"], "codex-2");

    // 5. Outside FullAccess, provider.login with handoff:'aside' requires explicit single-call
    //    human approval (allow_session = false). FullAccess runs it directly (the gate unit test
    //    covers that, since passing the gate here would launch the real Aside CLI).
    let (_auto_tid, auto_token) = mesh
        .start_thread("provider-lifecycle-aside-auto", RuntimeMode::Auto)
        .await;
    let aside_gated = goat_call(
        &mesh.mcp_url,
        &auto_token,
        "provider.login",
        json!({
            "host": "device-b",
            "instanceId": "codex-2",
            "action": "start",
            "handoff": "aside",
            "clientRequestId": "aside-gate-1"
        }),
    )
    .await;
    assert_eq!(aside_gated["status"], "needs_human", "{aside_gated}");

    // 6. provider.auth_respond on remote Mac B hard-rejects static API keys (`secret_ref`) with
    //    `remote_api_key_local_only` to preserve the Pen 2 credential boundary.
    let remote_api_key = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.auth_respond",
        json!({
            "host": "device-b",
            "instanceId": "codex-2",
            "flowId": "flow-1",
            "responseKind": "secret_ref",
            "secretRef": "secret-ref:0123456789abcdef0123456789abcdef",
            "clientRequestId": "resp-remote-key-1"
        }),
    )
    .await;
    assert_eq!(remote_api_key["status"], "error", "{remote_api_key}");
    assert_eq!(
        remote_api_key["error"]["reason"], "remote_api_key_local_only",
        "{remote_api_key}"
    );

    // 7. provider.remove deletes the added instance on Mac B only.
    let removed = goat_call(
        &mesh.mcp_url,
        &token,
        "provider.remove",
        json!({
            "host": "device-b",
            "instanceId": "codex-2",
            "clientRequestId": "rm-b-2"
        }),
    )
    .await;
    assert_eq!(removed["status"], "ok", "{removed}");
    assert_eq!(removed["value"]["removed"], true);
    let b_after_rm = mesh.b.host.current_providers().unwrap();
    assert!(
        !b_after_rm
            .iter()
            .any(|p| p.instance_id.as_str() == "codex-2"),
        "codex-2 must be deleted on Mac B"
    );

    mesh.close().await;
}

/// Only a person turns the Vault fence on or off: a full-access agent is refused, here and on another machine.
#[tokio::test]
async fn an_agent_never_changes_the_vault_fence() {
    let mesh = McpMesh::new().await;
    let (_tid, token) = mesh.start_thread("full", RuntimeMode::FullAccess).await;
    let schema = goat_call(
        &mesh.mcp_url,
        &token,
        "environment.settings_schema",
        json!({ "keys": ["vaultFenceEnabled"] }),
    )
    .await;
    assert_eq!(schema["status"], "ok", "{schema}");
    assert_eq!(schema["value"]["settings"][0]["writableBy"], "person_only");

    for (n, host) in [None, Some("device-b")].into_iter().enumerate() {
        for on in [true, false] {
            let mut args = json!({
                "clientRequestId": format!("fence-{n}-{on}"),
                "patch": { "vaultFenceEnabled": on, "promptSuggestions": false }
            });
            if let Some(host) = host {
                args["host"] = json!(host);
            }
            let refused =
                goat_call(&mesh.mcp_url, &token, "environment.settings_update", args).await;
            assert_eq!(refused["status"], "error", "{refused}");
            assert_eq!(refused["error"]["code"], "permission_denied", "{refused}");
            assert_eq!(
                refused["error"]["reason"], "setting_not_allowed",
                "{refused}"
            );
        }
    }
    for machine in [&mesh.a, &mesh.b] {
        let settings = machine.host.settings_store().get();
        assert!(!settings.vault_fence_enabled);
        assert!(settings.prompt_suggestions, "the whole patch is refused");
    }
    mesh.close().await;
}
