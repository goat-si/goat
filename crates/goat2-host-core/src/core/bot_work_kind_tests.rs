//! S1b: the host records `botWorkKind` on threads a bot's thread starts (`thread.start`,
//! `task.create`, `thread.launch`, a peer's `launch_thread`), refuses it from other callers,
//! and leaves people's threads unclassified.
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    BotId, BotWorkKind, BotWorkKindKnown, ClientFrame, MachineRef, ModelSelection,
    ProviderProbeResult, RunId, RuntimeMode, ServerProviderAuth, ServerProviderAuthStatus,
    ServerProviderModel, ServerProviderState, ThreadCard, ThreadId, ThreadKind,
};

use crate::api::{
    Caller, McpHost, SurfaceResult, TaskCreateArgs, ThreadLaunchArgs, ThreadStartMcpInput, WsHost,
    thread_start_input,
};
use crate::core::commands::{
    BOT_WORK_KIND_NOT_A_BOT, NewThread, bot_work_kind_for, create_thread, engine_config,
};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

const MODEL: &str = "gpt-6.1-terra";

fn selection() -> ModelSelection {
    ModelSelection {
        instance_id: "codex".into(),
        model: MODEL.into(),
        options: None,
    }
}

async fn make_host() -> (Host, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        grant_wait: Duration::ZERO,
        ..HostOptions::new(
            path.clone(),
            1,
            "ui-token".into(),
            path.display().to_string(),
        )
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    codex.set_probe(Ok(ProviderProbeResult {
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
        models: vec![
            serde_json::from_value::<ServerProviderModel>(serde_json::json!({
                "slug": MODEL, "name": MODEL, "isCustom": false,
                "supportsTextGeneration": true
            }))
            .unwrap(),
        ],
        checked_at: "2026-12-01T00:00:00Z".into(),
        message: None,
    }));
    let factories: std::collections::BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> = [(
        "codex".to_owned(),
        Arc::new(codex) as Arc<dyn crate::engine::EngineFactory>,
    )]
    .into();
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.set_machine(MachineRef {
        node_id: "local-dev".into(),
        name: "Local Dev".into(),
    });
    host.start(&[]).await.unwrap();
    host.command(ClientFrame::RefreshProviders {
        cwd: None,
        req_id: "init".into(),
        client_request_id: "init-refresh".into(),
        instance_id: None,
        refresh_models: Some(true),
    })
    .await
    .unwrap();
    (host, dir)
}

/// A calling thread with an active run: a bot's own conversation (`botId` set) or a person's.
fn caller(host: &Host, dir: &std::path::Path, name: &str, bot: bool) -> Caller {
    let kind = if bot {
        ThreadKind::Bot
    } else {
        ThreadKind::User
    };
    let card = create_thread(
        host,
        Some(ThreadId::new(name)),
        NewThread {
            kind: kind.clone(),
            title: name.into(),
            bot_id: bot.then(|| BotId::new("bot-1")),
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine_config(
                &selection(),
                RuntimeMode::FullAccess,
                dir.display().to_string(),
            ),
            project_id: None,
        },
    )
    .unwrap();
    assert_eq!(
        card.bot_work_kind, None,
        "a caller's own card is unclassified"
    );
    let run = RunId::new(format!("run-{name}"));
    host.inner.runtime.lock().unwrap().insert(
        card.id.clone(),
        crate::core::Runtime {
            active_run: Some(run.clone()),
            session_alive: true,
            process_generation: 1,
            ..crate::core::Runtime::default()
        },
    );
    Caller {
        thread_id: card.id,
        run_id: run,
        process_generation: 1,
        kind,
    }
}

fn started_card(host: &Host, result: &SurfaceResult) -> ThreadCard {
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("expected ok, got {result:?}");
    };
    let id = value["started"]["childThreadId"]
        .as_str()
        .or_else(|| value["childThreadId"].as_str())
        .or_else(|| value["threadId"].as_str())
        .unwrap_or_else(|| panic!("no thread id in {value}"));
    host.inner
        .store
        .card(&ThreadId::new(id))
        .expect("started card")
}

fn refused_invalid(result: &SurfaceResult) {
    let error = result
        .error()
        .unwrap_or_else(|| panic!("expected refusal, got {result:?}"));
    assert_eq!(error.reason, "invalid_params", "{result:?}");
    assert!(error.message.contains("botWorkKind"), "{result:?}");
}

fn start(task: &str, kind: Option<BotWorkKindKnown>) -> ThreadStartMcpInput {
    ThreadStartMcpInput {
        bot_work_kind: kind,
        ..thread_start_input(task)
    }
}

fn launch(title: &str, cwd: &std::path::Path, kind: Option<BotWorkKindKnown>) -> ThreadLaunchArgs {
    ThreadLaunchArgs {
        title: title.into(),
        host: None,
        project_id: None,
        cwd: Some(cwd.display().to_string()),
        scratch: None,
        generate_title: None,
        model_selection: None,
        runtime_mode: None,
        workspace_strategy: None,
        message: Some("work".into()),
        notify_on_completion: Some(false),
        report_delivery: None,
        client_request_id: None,
        bot_work_kind: kind,
    }
}

#[test]
fn the_rule_takes_a_bots_kind_else_its_workspace_and_refuses_other_callers() {
    let bot: ThreadCard = serde_json::from_value({
        let mut card: serde_json::Value = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        card["botId"] = "bot-1".into();
        card
    })
    .unwrap();
    let mut person = bot.clone();
    person.bot_id = None;
    let (coding, general) = (BotWorkKindKnown::Coding, BotWorkKindKnown::General);
    for worktree in [false, true] {
        assert_eq!(
            bot_work_kind_for(Some(&bot), Some(coding), worktree),
            Ok(Some(BotWorkKind::Coding))
        );
        assert_eq!(
            bot_work_kind_for(Some(&bot), Some(general), worktree),
            Ok(Some(BotWorkKind::General))
        );
        assert_eq!(bot_work_kind_for(Some(&person), None, worktree), Ok(None));
        assert_eq!(bot_work_kind_for(None, None, worktree), Ok(None));
        for caller in [Some(&person), None] {
            assert_eq!(
                bot_work_kind_for(caller, Some(coding), worktree),
                Err(BOT_WORK_KIND_NOT_A_BOT)
            );
        }
    }
    assert_eq!(
        bot_work_kind_for(Some(&bot), None, true),
        Ok(Some(BotWorkKind::Coding))
    );
    assert_eq!(
        bot_work_kind_for(Some(&bot), None, false),
        Ok(Some(BotWorkKind::General))
    );
}

#[tokio::test]
async fn thread_start_and_task_create_record_a_bots_kind_and_refuse_a_persons() {
    let (host, dir) = make_host().await;
    let bot = caller(&host, dir.path(), "bot-main", true);
    let person = caller(&host, dir.path(), "person-main", false);

    let coding = host
        .thread_start(&bot, start("fix the bug", Some(BotWorkKindKnown::Coding)))
        .await;
    let card = started_card(&host, &coding);
    assert_eq!(card.bot_work_kind, Some(BotWorkKind::Coding));
    assert_eq!(card.bot_id, Some(BotId::new("bot-1")));

    // A bot that names no kind, in the shared folder: GOAT 1's rule records general.
    let unnamed = host
        .thread_start(&bot, start("answer a question", None))
        .await;
    assert_eq!(
        started_card(&host, &unnamed).bot_work_kind,
        Some(BotWorkKind::General)
    );

    // task.create delegates locally through thread.start and keeps the bot's kind.
    let task = host
        .task_create(
            &bot,
            TaskCreateArgs {
                task: "write the summary".into(),
                title: None,
                cwd: None,
                host: None,
                model: None,
                target: None,
                runtime_mode: None,
                role: None,
                continue_from: None,
                isolation: None,
                mode: None,
                timeout_ms: None,
                client_request_id: None,
                machine: None,
                bot_work_kind: Some(BotWorkKindKnown::General),
            },
        )
        .await;
    assert_eq!(
        started_card(&host, &task).bot_work_kind,
        Some(BotWorkKind::General)
    );

    // A person's thread: no kind recorded; naming one is refused and starts nothing.
    let plain = host.thread_start(&person, start("plain child", None)).await;
    assert_eq!(started_card(&host, &plain).bot_work_kind, None);
    let before = host.inner.store.cards().len();
    refused_invalid(
        &host
            .thread_start(&person, start("sneaky", Some(BotWorkKindKnown::Coding)))
            .await,
    );
    assert_eq!(
        host.inner.store.cards().len(),
        before,
        "a refused start creates no thread"
    );
}

#[tokio::test]
async fn thread_launch_records_a_bots_kind_and_refuses_a_persons() {
    let (host, dir) = make_host().await;
    let bot = caller(&host, dir.path(), "bot-main", true);
    let person = caller(&host, dir.path(), "person-main", false);

    let coding = host
        .thread_launch(
            &bot,
            launch("Fix checkout", dir.path(), Some(BotWorkKindKnown::Coding)),
        )
        .await;
    let card = started_card(&host, &coding);
    assert_eq!(card.bot_work_kind, Some(BotWorkKind::Coding));
    assert!(card.launched_by.is_some(), "a launch keeps its lineage");

    let unnamed = host
        .thread_launch(&bot, launch("Reply", dir.path(), None))
        .await;
    assert_eq!(
        started_card(&host, &unnamed).bot_work_kind,
        Some(BotWorkKind::General)
    );

    let plain = host
        .thread_launch(&person, launch("Mine", dir.path(), None))
        .await;
    assert_eq!(started_card(&host, &plain).bot_work_kind, None);
    let before = host.inner.store.cards().len();
    refused_invalid(
        &host
            .thread_launch(
                &person,
                launch("Sneaky", dir.path(), Some(BotWorkKindKnown::Coding)),
            )
            .await,
    );
    assert_eq!(
        host.inner.store.cards().len(),
        before,
        "a refused launch creates no thread"
    );
}

#[tokio::test]
async fn a_peers_launch_records_the_kind_its_origin_sent() {
    use crate::api::ReportDeliveryMode;
    use crate::mcp::remote_dispatch::{
        OpenedPeerStream, PeerDialer, PeerRpcBody, PeerRpcRequest, RemoteDialError, RemoteWorkKind,
        handle_peer_rpc,
    };
    use crate::ws::peer::Peer;

    let (host, dir) = make_host().await;
    struct BoundPeer;
    #[async_trait::async_trait]
    impl PeerDialer for BoundPeer {
        async fn open_rpc_stream(&self, _host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            Err(RemoteDialError::UnknownPeer("unused".into()))
        }
        fn is_bound_peer(&self, node_id: &str) -> bool {
            node_id == "bbbbbbbbbbbbbbbbbbbbbbbbbb"
        }
    }
    host.set_peer_dialer(Arc::new(BoundPeer));
    let peer = Peer {
        node_id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        name: "origin".into(),
    };
    let mut kinds = Vec::new();
    for (n, kind) in [
        Some(BotWorkKindKnown::Coding),
        Some(BotWorkKindKnown::General),
        None,
    ]
    .into_iter()
    .enumerate()
    {
        let reply = handle_peer_rpc(
            &host,
            &peer,
            PeerRpcRequest {
                req_id: format!("rpc-{n}"),
                body: PeerRpcBody::LaunchThread {
                    caller_thread_id: ThreadId::new("thr_origin_bot"),
                    caller_runtime_mode: RuntimeMode::FullAccess,
                    correlation_id: format!("corr-{n}"),
                    work_kind: RemoteWorkKind::Launch,
                    title: format!("Remote work {n}"),
                    project_id: None,
                    cwd: Some(dir.path().display().to_string()),
                    scratch: None,
                    model_selection: Some(selection()),
                    fallback_model_selection: None,
                    runtime_mode: Some(RuntimeMode::FullAccess),
                    workspace_strategy: None,
                    message: None,
                    notify_on_completion: false,
                    report_delivery: ReportDeliveryMode::None,
                    client_request_id: None,
                    caller_thread_title: None,
                    launched_by: None,
                    bot_work_kind: kind,
                },
            },
        )
        .await;
        assert!(reply.ok, "{reply:?}");
        let id = reply
            .value
            .as_ref()
            .and_then(|v| v["threadId"].as_str())
            .unwrap();
        kinds.push(
            host.inner
                .store
                .card(&ThreadId::new(id))
                .unwrap()
                .bot_work_kind,
        );
    }
    assert_eq!(
        kinds,
        [Some(BotWorkKind::Coding), Some(BotWorkKind::General), None]
    );
}
