//! Issue #5975 regression & security boundary tests:
//! Pen-2-launched Full Access `ThreadKind::User` threads (`personal_origin == true` + live
//! `PeerCapability::ControlThreads`) during strictly person-driven turns may `thread.read`,
//! `thread.send` (local and remote, including `waitForReply`), `thread.wait`, and
//! `thread.turn_diff`, while every untrusted-data, capability-laundering, non-FullAccess,
//! Plan-mode, worker, restricted-bot, downgraded-peer, and personal-data boundary stays denied.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::bot::BotSessionCapabilities as Caps;
use goat2_contracts::{
    Actor, ClientFrame, ComposerContextRecord, CreationSource, DeliveredAs, DeliveryOutcome,
    HostFrame, InputDelivered, InputId, InputMode, InputSource, InputSteering, ItemId,
    LaunchLineage, LaunchLineageKind, LaunchLineageVia, LogEvent, MachineRef, MeshHello,
    ModelSelection, ParentRef, ProjectText, ProviderInteractionMode, RunId, RuntimeMode, ThreadId,
    ThreadKind,
};
use goat2_host_peer::access::PeerAccess;
use goat2_host_peer::peer::{MESH_CAPABILITIES, PeerRole};
use serde_json::json;
use tokio_tungstenite::tungstenite::Message;

use crate::api::{
    Caller, McpHost, SurfaceResult, ThreadListArgs, ThreadReadArgs, ThreadSearchArgs,
    ThreadSendArgs, ThreadTurnDiffArgs, ThreadWaitArgs, WsHost,
};
use crate::core::commands::{NewThread, create_thread, engine_config};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::mcp::remote_dispatch::{
    OpenedPeerStream, PeerDialer, RemoteDialError, RemoteOriginBinding, RemoteWorkKind,
    handle_peer_rpc_with_access,
};
use crate::stall::StallRecorder;
use crate::surface::HostMcp;
use crate::ws::peer::Peer;

pub(super) const HUB_NODE: &str = "3c8c75d1-921f-40c9-9642-4a7c436875bf";
pub(super) const WIN_NODE: &str = "win-desktop-7ita50e";
const ORIGIN_THREAD: &str = "thr_origin_on_mbp_hub";

pub(super) struct TwoHostDialer {
    pub(super) local_node: String,
    pub(super) remote_node: String,
    pub(super) receiver: Host,
    pub(super) receiver_access: Arc<PeerAccess>,
    pub(super) on_wait: Option<Arc<tokio::sync::Notify>>,
}

#[async_trait]
impl PeerDialer for TwoHostDialer {
    async fn open_rpc_stream(&self, target: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        if target != self.remote_node {
            return Err(RemoteDialError::UnknownPeer(target.to_owned()));
        }
        let (a, b) = tokio::io::duplex(256 * 1024);
        let receiver = self.receiver.clone();
        let access = self.receiver_access.clone();
        let peer_id = self.local_node.clone();
        let remote_id = self.remote_node.clone();
        let on_wait = self.on_wait.clone();
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(b).await.unwrap();
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: MESH_CAPABILITIES.iter().map(|c| (*c).to_owned()).collect(),
                    host_version: "test".into(),
                },
                machine: MachineRef {
                    node_id: remote_id.clone(),
                    name: remote_id,
                },
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();
            let peer = Peer {
                node_id: peer_id.clone(),
                name: peer_id,
            };
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let req: goat2_host_peer::rpc::PeerRpcRequest =
                    serde_json::from_str(&text).unwrap();
                if matches!(
                    req.body,
                    goat2_host_peer::rpc::PeerRpcBody::WaitThread { .. }
                ) && let Some(notify) = &on_wait
                {
                    notify.notify_one();
                }
                let resp = handle_peer_rpc_with_access(&receiver, &peer, req, Some(&access)).await;
                let _ = ws
                    .send(Message::Text(serde_json::to_string(&resp).unwrap().into()))
                    .await;
            }
        });
        Ok(OpenedPeerStream {
            stream: crate::ws::peer::peer_io(Vec::new(), a),
            peer_node_id: self.remote_node.clone(),
            peer_name: self.remote_node.clone(),
            expect_device: None,
        })
    }

    fn is_bound_peer(&self, node_id: &str) -> bool {
        node_id == self.remote_node
    }
}

pub(super) async fn open_host_with_engine(dir: &Path, node: &str) -> (Host, Arc<FakeEngine>) {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let engine = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    }));
    let host = Host::open(
        HostOptions::new(dir.to_path_buf(), 1, "t".into(), dir.display().to_string())
            .with_peer_tools(Arc::new(crate::McpDispatch)),
        Arc::new(store),
        engine.clone(),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.set_machine(MachineRef {
        node_id: node.into(),
        name: node.into(),
    });
    host.start(&[]).await.unwrap();
    (host, engine)
}

async fn open_host(dir: &Path, node: &str) -> Host {
    open_host_with_engine(dir, node).await.0
}

pub(super) fn full_access_peer_table(self_node: &str, other_node: &str) -> Arc<PeerAccess> {
    let access = PeerAccess::new(self_node);
    access.set_members(BTreeSet::from([
        self_node.to_owned(),
        other_node.to_owned(),
    ]));
    access
}

fn model() -> ModelSelection {
    ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-5".into(),
        options: None,
    }
}

fn remote_lineage() -> LaunchLineage {
    LaunchLineage {
        kind: LaunchLineageKind::Launch,
        thread_id: ProjectText::parse(ORIGIN_THREAD).unwrap(),
        environment_id: Some(ProjectText::parse(HUB_NODE).unwrap()),
        environment_label: Some("mbp-hub".into()),
        thread_title: Some("Hub Coordinator".into()),
        via: Some(LaunchLineageVia::ThreadLaunch),
        work_kind: None,
        run_id: None,
    }
}

#[allow(clippy::too_many_arguments)] // reason: test fixture builder for remote-launched thread permutations
pub(super) fn create_remote_launched(
    host: &Host,
    id: &str,
    kind: ThreadKind,
    mode: RuntimeMode,
    interaction_mode: Option<ProviderInteractionMode>,
    work_kind: RemoteWorkKind,
    personal_origin: bool,
    bind: bool,
) -> ThreadId {
    let mut engine = engine_config(&model(), mode.clone(), host.options().default_cwd.clone());
    engine.interaction_mode = interaction_mode;
    let card = create_thread(
        host,
        Some(ThreadId::new(id)),
        NewThread {
            kind,
            title: id.into(),
            bot_id: None,
            parent: None,
            launched_by: Some(remote_lineage()),
            bot_work_kind: None,
            side_chat_of: None,
            engine,
            project_id: None,
        },
    )
    .unwrap();
    if bind {
        host.remote_dispatch()
            .state
            .lock()
            .unwrap()
            .persisted
            .origin_bindings
            .insert(
                card.id.as_str().to_owned(),
                RemoteOriginBinding {
                    thread_id: card.id.clone(),
                    origin_peer_node_id: HUB_NODE.into(),
                    origin_peer_name: "mbp-hub".into(),
                    origin_thread_id: ThreadId::new(ORIGIN_THREAD),
                    origin_thread_title: Some("Hub Coordinator".into()),
                    correlation_id: format!("corr-{id}"),
                    notify_on_completion: false,
                    report_delivery: Default::default(),
                    work_kind,
                    runtime_mode_ceiling: mode,
                    next_report_seq: 0,
                    report_receipts: Default::default(),
                    created_at: "2026-12-14T00:00:00Z".into(),
                    completion_seq: None,
                    personal_origin,
                    inside_origin: false,
                },
            );
    }
    card.id
}

pub(super) fn create_local_thread(host: &Host, id: &str, mode: RuntimeMode) -> ThreadId {
    create_thread(
        host,
        Some(ThreadId::new(id)),
        NewThread {
            kind: ThreadKind::User,
            title: id.into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine_config(&model(), mode, host.options().default_cwd.clone()),
            project_id: None,
        },
    )
    .unwrap()
    .id
}

async fn wait_active_run(host: &Host, thread_id: &ThreadId) -> RunId {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Some(run_id) = host
            .store()
            .card(thread_id)
            .and_then(|c| c.active_run_id)
            .filter(|r| {
                host.runtime_of(thread_id)
                    .and_then(|rt| rt.active_run)
                    .as_ref()
                    == Some(r)
            })
        {
            return run_id;
        }
        // discipline-allow: test-fixed-sleep bounded poll of host state (10 s cap), no child output read
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for active run on {thread_id}");
}

pub(super) fn active_caller(
    host: &Host,
    thread_id: &ThreadId,
    run_id: RunId,
    kind: ThreadKind,
) -> Caller {
    let generation = host
        .runtime_of(thread_id)
        .map_or(1, |rt| rt.process_generation);
    Caller {
        thread_id: thread_id.clone(),
        run_id,
        process_generation: generation,
        kind,
    }
}

pub(super) async fn send_person_turn(
    host: &Host,
    thread_id: &ThreadId,
    key: &str,
    text: &str,
    records: Option<Vec<ComposerContextRecord>>,
) -> RunId {
    WsHost::command(
        host,
        ClientFrame::SendInput {
            machine: None,
            context_records: records,
            req_id: format!("req-{key}"),
            client_request_id: key.into(),
            thread_id: thread_id.clone(),
            text: text.into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        },
    )
    .await
    .unwrap();
    wait_active_run(host, thread_id).await
}

fn append_synthetic_run(
    host: &Host,
    thread_id: &ThreadId,
    run_id: &str,
    inputs: Vec<goat2_contracts::InputAccepted>,
) -> Caller {
    let input_ids: Vec<InputId> = inputs.iter().map(|i| i.input_id.clone()).collect();
    let mut events: Vec<LogEvent> = inputs.into_iter().map(LogEvent::InputAccepted).collect();
    events.push(LogEvent::RunStarted(goat2_contracts::RunStarted {
        run_id: RunId::new(run_id),
        input_ids,
        generation: 1,
        engine_ref: None,
    }));
    host.append(thread_id, events).unwrap();
    let kind = host.store().card(thread_id).unwrap().kind;
    let run = RunId::new(run_id);
    host.runtime_update(thread_id, |rt| {
        rt.kind = Some(kind.clone());
        rt.active_run = Some(run.clone());
        rt.process_generation = 1;
        rt.session_alive = true;
    });
    Caller {
        thread_id: thread_id.clone(),
        run_id: run,
        process_generation: 1,
        kind,
    }
}

fn input_accepted(
    id: &str,
    from: InputSource,
    created_by: Option<Actor>,
    creation_source: Option<CreationSource>,
) -> goat2_contracts::InputAccepted {
    goat2_contracts::InputAccepted {
        input_id: InputId::new(id),
        from,
        mode: InputMode::Followup,
        text: "hello".into(),
        attachments: Vec::new(),
        context_records: Vec::new(),
        client_request_id: format!("key-{id}"),
        created_by,
        sender_thread_id: None,
        creation_source,
        kind: None,
        source: None,
        request_hash: None,
        starts_run: true,
        model_override: None,
        quoted_message: None,
        trigger: None,
    }
}

pub(super) fn err_reason(res: &SurfaceResult) -> Option<&str> {
    res.error().map(|e| e.reason.as_str())
}

#[tokio::test]
async fn pen2_full_access_person_turn_allows_local_and_remote_read_send_wait_diff_while_keeping_personal_caps_off()
 {
    let (dir_win, dir_hub) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let win = open_host(dir_win.path(), WIN_NODE).await;
    let hub = open_host(dir_hub.path(), HUB_NODE).await;

    let win_access = full_access_peer_table(WIN_NODE, HUB_NODE);
    let hub_access = full_access_peer_table(HUB_NODE, WIN_NODE);
    win.secrets_state()
        .memory()
        .set_peer_access(Some(win_access.clone()));
    hub.secrets_state()
        .memory()
        .set_peer_access(Some(hub_access.clone()));
    win.set_peer_dialer(Arc::new(TwoHostDialer {
        local_node: WIN_NODE.into(),
        remote_node: HUB_NODE.into(),
        receiver: hub.clone(),
        receiver_access: hub_access.clone(),
        on_wait: None,
    }));
    hub.set_peer_dialer(Arc::new(TwoHostDialer {
        local_node: HUB_NODE.into(),
        remote_node: WIN_NODE.into(),
        receiver: win.clone(),
        receiver_access: win_access.clone(),
        on_wait: None,
    }));

    let remote_target = create_local_thread(
        &hub,
        "thr_b7d6577e3993f2d703cc8065810ed9a4",
        RuntimeMode::FullAccess,
    );
    let local_target = create_local_thread(&win, "thr_local_peer_chat", RuntimeMode::FullAccess);
    let launched = create_remote_launched(
        &win,
        "thr_win_pen2_full",
        ThreadKind::User,
        RuntimeMode::FullAccess,
        None,
        RemoteWorkKind::Launch,
        true,
        true,
    );

    // Agent-facing effective_thread_capabilities stays NO_PERSONAL_CAPABILITIES.
    assert_eq!(
        crate::bot::capabilities::effective_thread_capabilities(&win, &launched),
        Caps::NO_PERSONAL_CAPABILITIES
    );

    // Human directly types in the chat mentioning the remote thread on mbp-hub.
    let run_id = send_person_turn(
        &win,
        &launched,
        "owner-mention-turn",
        "Check this thread on mbp-hub and reply to it",
        Some(vec![ComposerContextRecord::thread(
            "thread_1",
            remote_target.as_str().to_owned(),
            Some("Hub Thread"),
            Some(MachineRef {
                node_id: HUB_NODE.into(),
                name: "mbp-hub".into(),
            }),
        )]),
    )
    .await;
    let caller = active_caller(&win, &launched, run_id, ThreadKind::User);

    // 1. Remote thread.read succeeds.
    let read_remote = win
        .mcp()
        .thread_read(
            &caller,
            serde_json::from_value::<ThreadReadArgs>(json!({
                "threadId": remote_target,
                "host": HUB_NODE,
            }))
            .unwrap(),
        )
        .await;
    assert!(
        read_remote.is_ok(),
        "remote thread.read failed: {read_remote:?}"
    );

    // 2. Local thread.read succeeds.
    let read_local = win
        .mcp()
        .thread_read(
            &caller,
            serde_json::from_value::<ThreadReadArgs>(json!({
                "threadId": local_target,
            }))
            .unwrap(),
        )
        .await;
    assert!(
        read_local.is_ok(),
        "local thread.read failed: {read_local:?}"
    );

    // 3. Remote thread.send succeeds and lands on hub.
    let send_remote = win
        .mcp()
        .thread_send(
            &caller,
            serde_json::from_value::<ThreadSendArgs>(json!({
                "threadId": remote_target,
                "host": HUB_NODE,
                "text": "Status update from Windows Full Access person turn",
                "clientRequestId": "remote-send-1",
            }))
            .unwrap(),
        )
        .await;
    assert!(
        send_remote.is_ok(),
        "remote thread.send failed: {send_remote:?}"
    );
    if let SurfaceResult::Ok { value, .. } = &send_remote {
        // The peer's receipt names no title, kind or bot. The preview is this machine's own text.
        assert_eq!(
            value["messagePreview"],
            "Status update from Windows Full Access person turn"
        );
        assert_eq!(value.get("targetKind"), None);
    }

    // 4. Local thread.send succeeds (passes BOTH thread_send.rs AND recipient accept.rs!).
    let send_local = win
        .mcp()
        .thread_send(
            &caller,
            serde_json::from_value::<ThreadSendArgs>(json!({
                "threadId": local_target,
                "text": "Status update to local thread",
                "clientRequestId": "local-send-1",
            }))
            .unwrap(),
        )
        .await;
    assert!(
        send_local.is_ok(),
        "local thread.send failed: {send_local:?}"
    );

    // 5. Local and remote thread.turn_diff succeed.
    let diff_local = win
        .mcp()
        .thread_turn_diff(
            &caller,
            serde_json::from_value::<ThreadTurnDiffArgs>(json!({
                "threadId": local_target,
                "fromTurnCount": 0,
                "toTurnCount": 0,
            }))
            .unwrap(),
        )
        .await;
    assert!(
        diff_local.is_ok(),
        "local thread.turn_diff failed: {diff_local:?}"
    );

    let diff_remote = crate::mcp::remote_dispatch::surface_with_host(
        &win,
        &caller,
        "thread.turn_diff",
        &json!({
            "threadId": remote_target,
            "host": HUB_NODE,
            "fromTurnCount": 0,
            "toTurnCount": 0,
        }),
    )
    .await
    .expect("remote surface handled");
    assert!(
        diff_remote.is_ok(),
        "remote thread.turn_diff failed: {diff_remote:?}"
    );

    // 6. Personal memory, thread.list, thread.search, personal skills & secrets STAY DENIED.
    let list_res = win
        .mcp()
        .thread_list(&caller, ThreadListArgs::default())
        .await;
    assert_eq!(err_reason(&list_res), Some("capability_denied"));

    let search_res = win
        .mcp()
        .thread_search(
            &caller,
            serde_json::from_value::<ThreadSearchArgs>(json!({ "query": "update" })).unwrap(),
        )
        .await;
    assert_eq!(err_reason(&search_res), Some("capability_denied"));

    let mem_res = win
        .mcp()
        .memory_read(
            &caller,
            crate::api::MemoryReadArgs {
                path: "USER.md".into(),
                include_history: None,
            },
        )
        .await;
    assert_eq!(err_reason(&mem_res), Some("capability_denied"));

    for (path, args) in [
        ("skill.list", json!({ "scope": "global" })),
        ("secret.list", json!({})),
        (
            "secret.locate_peer_vault",
            json!({"origin": "https://a.example"}),
        ),
        (
            "secret.fetch",
            json!({"secret":"K", "url":"https://api.example.com/", "headers":{"Authorization":"Bearer {{secret}}"}}),
        ),
    ] {
        let res = crate::mcp::control_extended::handle_host(&win, &caller, path, args)
            .await
            .unwrap();
        assert_eq!(err_reason(&res), Some("capability_denied"), "{path}");
    }

    win.shutdown().await;
    hub.shutdown().await;
}

#[tokio::test]
async fn unattended_tainted_downgraded_and_restricted_cases_stay_strictly_denied() {
    let (dir_win, dir_hub) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let win = open_host(dir_win.path(), WIN_NODE).await;
    let hub = open_host(dir_hub.path(), HUB_NODE).await;
    let win_access = full_access_peer_table(WIN_NODE, HUB_NODE);
    let hub_access = full_access_peer_table(HUB_NODE, WIN_NODE);
    win.secrets_state()
        .memory()
        .set_peer_access(Some(win_access.clone()));
    hub.secrets_state()
        .memory()
        .set_peer_access(Some(hub_access.clone()));
    win.set_peer_dialer(Arc::new(TwoHostDialer {
        local_node: WIN_NODE.into(),
        remote_node: HUB_NODE.into(),
        receiver: hub.clone(),
        receiver_access: hub_access.clone(),
        on_wait: None,
    }));

    let remote_target = create_local_thread(&hub, "thr_hub_secret", RuntimeMode::FullAccess);
    let local_target = create_local_thread(&win, "thr_win_secret", RuntimeMode::FullAccess);

    let assert_both_denied = |label: &'static str, caller: Caller| {
        let win = win.clone();
        let remote_target = remote_target.clone();
        let local_target = local_target.clone();
        async move {
            let r_local = win
                .mcp()
                .thread_read(
                    &caller,
                    serde_json::from_value::<ThreadReadArgs>(json!({ "threadId": local_target }))
                        .unwrap(),
                )
                .await;
            assert_eq!(
                err_reason(&r_local),
                Some("capability_denied"),
                "{label}: local thread.read must be denied, got {r_local:?}"
            );
            let r_remote = win
                .mcp()
                .thread_read(
                    &caller,
                    serde_json::from_value::<ThreadReadArgs>(json!({
                        "threadId": remote_target,
                        "host": HUB_NODE,
                    }))
                    .unwrap(),
                )
                .await;
            assert_eq!(
                err_reason(&r_remote),
                Some("capability_denied"),
                "{label}: remote thread.read must be denied, got {r_remote:?}"
            );
            let s_remote = win
                .mcp()
                .thread_send(
                    &caller,
                    serde_json::from_value::<ThreadSendArgs>(json!({
                        "threadId": remote_target,
                        "host": HUB_NODE,
                        "text": "should fail",
                    }))
                    .unwrap(),
                )
                .await;
            assert!(
                matches!(
                    err_reason(&s_remote),
                    Some(
                        "cross_context_capability_denied"
                            | "capability_denied"
                            | "plan_mode_read_only"
                            | "read_only_worker_parent_only"
                            | "runtime_mode_escalation_denied"
                    )
                ),
                "{label}: remote thread.send must fail with a policy denial, got {s_remote:?}"
            );
            let s_local = win
                .mcp()
                .thread_send(
                    &caller,
                    serde_json::from_value::<ThreadSendArgs>(json!({
                        "threadId": local_target,
                        "text": "should fail",
                    }))
                    .unwrap(),
                )
                .await;
            assert!(
                matches!(
                    err_reason(&s_local),
                    Some(
                        "cross_context_capability_denied"
                            | "capability_denied"
                            | "plan_mode_read_only"
                            | "read_only_worker_parent_only"
                            | "runtime_mode_escalation_denied"
                    )
                ),
                "{label}: local thread.send must fail with a policy denial, got {s_local:?}"
            );
        }
    };

    let mk = |id, kind, mode, imode, wk, po| {
        create_remote_launched(&win, id, kind, mode, imode, wk, po, true)
    };
    let mk_ok = |id| {
        mk(
            id,
            ThreadKind::User,
            RuntimeMode::FullAccess,
            None,
            RemoteWorkKind::Launch,
            true,
        )
    };
    let agent_in = |id| {
        input_accepted(
            id,
            InputSource::System,
            Some(Actor::Agent),
            Some(CreationSource::Mcp),
        )
    };
    let user_in = |id| input_accepted(id, InputSource::User, None, None);

    // 1. Unattended remote launch run (System/Agent/Mcp input).
    let t_unattended = mk_ok("thr_unattended");
    let c_unattended = append_synthetic_run(
        &win,
        &t_unattended,
        "run_unattended",
        vec![agent_in("in_l")],
    );
    assert_both_denied("unattended remote launch", c_unattended).await;

    // 2. Person steer into an already-running unattended remote-launch turn MUST stay denied!
    win.append(
        &t_unattended,
        vec![
            LogEvent::InputAccepted(user_in("in_person_steer")),
            LogEvent::InputDelivered(InputDelivered {
                input_id: InputId::new("in_person_steer"),
                run_id: RunId::new("run_unattended"),
                delivered_as: DeliveredAs::Steer,
                outcome: DeliveryOutcome::Accepted,
            }),
        ],
    )
    .unwrap();
    assert_both_denied(
        "person steer into unattended run",
        active_caller(
            &win,
            &t_unattended,
            RunId::new("run_unattended"),
            ThreadKind::User,
        ),
    )
    .await;

    // 3. Mixed batch (person + agent input in RunStarted.input_ids).
    let t_mixed = mk_ok("thr_mixed");
    let c_mixed = append_synthetic_run(
        &win,
        &t_mixed,
        "run_mixed",
        vec![user_in("in_p"), agent_in("in_a")],
    );
    assert_both_denied("mixed batch", c_mixed).await;

    // 4. Mid-run untrusted steer taints a person-started run.
    let t_tainted = mk_ok("thr_tainted");
    let c_tainted = append_synthetic_run(&win, &t_tainted, "run_tainted", vec![user_in("in_ok")]);
    win.append(
        &t_tainted,
        vec![
            LogEvent::InputAccepted(agent_in("in_bad_steer")),
            LogEvent::InputSteering(InputSteering {
                input_id: InputId::new("in_bad_steer"),
                run_id: RunId::new("run_tainted"),
            }),
        ],
    )
    .unwrap();
    assert_both_denied("mid-run untrusted steer taint", c_tainted).await;

    // 5-8. personal_origin == false, RemoteWorkKind::Task, ApprovalRequired, Plan mode.
    for (label, tid, run, inp) in [
        (
            "personal_origin false",
            mk(
                "thr_unvouched",
                ThreadKind::User,
                RuntimeMode::FullAccess,
                None,
                RemoteWorkKind::Launch,
                false,
            ),
            "run_unvouched",
            "in_u",
        ),
        (
            "remote task worker",
            mk(
                "thr_remote_task",
                ThreadKind::Worker,
                RuntimeMode::FullAccess,
                None,
                RemoteWorkKind::Task,
                true,
            ),
            "run_task",
            "in_tk",
        ),
        (
            "ApprovalRequired mode",
            mk(
                "thr_approval_req",
                ThreadKind::User,
                RuntimeMode::ApprovalRequired,
                None,
                RemoteWorkKind::Launch,
                true,
            ),
            "run_approval",
            "in_ap",
        ),
        (
            "Plan mode",
            mk(
                "thr_plan_mode",
                ThreadKind::User,
                RuntimeMode::FullAccess,
                Some(ProviderInteractionMode::Plan),
                RemoteWorkKind::Launch,
                true,
            ),
            "run_plan",
            "in_pl",
        ),
    ] {
        let c = append_synthetic_run(&win, &tid, run, vec![user_in(inp)]);
        assert_both_denied(label, c).await;
    }

    // 9. Child worker under a remote-launched thread.
    let t_child = create_thread(
        &win,
        Some(ThreadId::new("thr_child_of_remote")),
        NewThread {
            kind: ThreadKind::Worker,
            title: "child".into(),
            bot_id: None,
            parent: Some(ParentRef::new(
                t_unattended.clone(),
                goat2_contracts::ItemId::new("it_1"),
            )),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine_config(
                &model(),
                RuntimeMode::FullAccess,
                win.options().default_cwd.clone(),
            ),
            project_id: None,
        },
    )
    .unwrap()
    .id;
    let c_child = append_synthetic_run(&win, &t_child, "run_child", vec![user_in("in_ch")]);
    assert_both_denied("child worker under remote launch", c_child).await;

    // 10. Origin peer downgraded Full -> Worker MUST immediately fail closed (A-Gate Sec P1-4)!
    let t_downgraded = mk_ok("thr_downgraded_peer");
    let c_downgraded = append_synthetic_run(
        &win,
        &t_downgraded,
        "run_downgraded",
        vec![input_accepted("in_dg", InputSource::User, None, None)],
    );
    win_access.set_member_role(HUB_NODE, PeerRole::Worker);
    assert_both_denied("origin peer downgraded to Worker", c_downgraded).await;

    // Restore full peer role, then test peer_access == None fails closed.
    win.secrets_state().memory().set_peer_access(None);
    let c_no_access = active_caller(
        &win,
        &t_downgraded,
        RunId::new("run_downgraded"),
        ThreadKind::User,
    );
    assert_both_denied("peer_access unavailable", c_no_access.clone()).await;

    // Also test thread.wait remote host guard when denied.
    let wait_res = win
        .mcp()
        .thread_wait(
            &c_no_access,
            serde_json::from_value::<ThreadWaitArgs>(json!({
                "threadId": remote_target,
                "host": HUB_NODE,
                "returnReply": true,
            }))
            .unwrap(),
        )
        .await;
    assert_eq!(err_reason(&wait_res), Some("capability_denied"));

    win.shutdown().await;
    hub.shutdown().await;
}

/// The report of a task another machine started is read there, so the link of the artifact it made names
/// this machine. The task still reaches no other thread's artifacts here, and a launch nobody vouched for
/// is not told the machine's id.
#[tokio::test]
async fn a_remote_tasks_artifact_link_names_the_machine_that_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path(), WIN_NODE).await;
    let call = async |thread: &ThreadId, path: &str, args: serde_json::Value| {
        let caller = active_caller(&host, thread, RunId::new("run_art"), ThreadKind::Worker);
        crate::mcp::artifacts::handle_host(&host, &caller, path, args)
            .await
            .unwrap()
    };
    let note = json!({"title":"Report","kind":"markdown","text":"x","clientRequestId":"make"});
    let made = async |thread: &ThreadId| match call(thread, "artifact.create", note.clone()).await {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("{other:?}"),
    };
    for (id, vouched) in [("thr_vouched", true), ("thr_unvouched", false)] {
        let task = create_remote_launched(
            &host,
            id,
            ThreadKind::Worker,
            RuntimeMode::FullAccess,
            None,
            RemoteWorkKind::Task,
            vouched,
            true,
        );
        let value = made(&task).await;
        let artifact = value["artifact"]["artifactId"].as_str().unwrap();
        let machine = if vouched {
            format!("?host={WIN_NODE}")
        } else {
            String::new()
        };
        assert_eq!(
            value["link"],
            format!("[Report](goat-artifact://v1/{artifact}{machine})"),
            "{id}"
        );
        // A worker of the task hands its link up through the same report.
        let worker = create_thread(
            &host,
            Some(ThreadId::new(format!("{id}_worker"))),
            NewThread {
                kind: ThreadKind::Worker,
                title: id.into(),
                bot_id: None,
                parent: Some(ParentRef::new(task.clone(), ItemId::new("item_start"))),
                launched_by: None,
                bot_work_kind: None,
                side_chat_of: None,
                engine: engine_config(
                    &model(),
                    RuntimeMode::FullAccess,
                    host.options().default_cwd.clone(),
                ),
                project_id: None,
            },
        )
        .unwrap()
        .id;
        let link = made(&worker).await["link"].as_str().unwrap().to_owned();
        assert_eq!(link.contains("?host="), vouched, "{id}: {link}");
        let local = create_local_thread(&host, &format!("{id}_local"), RuntimeMode::FullAccess);
        let private = made(&local).await["artifact"]["artifactId"].clone();
        match call(&task, "artifact.read", json!({"artifactId":private})).await {
            SurfaceResult::Error { error } => assert_eq!(error.reason, "capability_denied"),
            other => panic!("{id}: {other:?}"),
        }
    }
    host.shutdown().await;
}
