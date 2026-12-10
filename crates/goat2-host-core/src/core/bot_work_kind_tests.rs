//! S1b: the host records `botWorkKind` on threads a bot's thread starts (`thread.start`,
//! `task.create`, `thread.launch`, a peer's `launch_thread`), refuses it from other callers
//! (also a person's thread that carries a `botId`), and leaves people's threads unclassified.
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    BotFace, BotId, BotWorkKind, BotWorkKindKnown, ClientFrame, MachineRef, ModelSelection,
    ProviderProbeResult, RunId, RuntimeMode, ServerProviderAuth, ServerProviderAuthStatus,
    ServerProviderModel, ServerProviderState, ThreadCard, ThreadId, ThreadKind,
};

use crate::api::{
    Caller, McpHost, ReportDeliveryMode, SurfaceResult, TaskCreateArgs, ThreadLaunchArgs,
    ThreadStartMcpInput, WsHost, thread_start_input,
};
use crate::core::commands::{
    BOT_WORK_KIND_NOT_A_BOT, NewThread, bot_work_kind_for, create_thread, engine_config,
    is_bot_work_caller,
};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::mcp::remote_dispatch::{
    OpenedPeerStream, PeerDialer, PeerRpcBody, PeerRpcRequest, RemoteDialError, RemoteWorkKind,
    handle_peer_rpc,
};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;
use crate::ws::peer::Peer;

const MODEL: &str = "gpt-6.1-terra";

pub(crate) fn selection() -> ModelSelection {
    ModelSelection {
        instance_id: "codex".into(),
        model: MODEL.into(),
        options: None,
    }
}

pub(crate) async fn make_host() -> (Host, tempfile::TempDir) {
    let (host, dir, _) = make_host_with(
        |_| {},
        FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        },
    )
    .await;
    (host, dir)
}

/// [make_host] with its options adjusted and the fake engine's script, keeping the engine's
/// control handle.
pub(crate) async fn make_host_with(
    configure: impl FnOnce(&mut HostOptions),
    script: FakeScript,
) -> (Host, tempfile::TempDir, FakeEngine) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions {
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
    configure(&mut opts);
    let codex = FakeEngine::new(script);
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
        Arc::new(codex.clone()) as Arc<dyn crate::engine::EngineFactory>,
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
        machine: None,
        req_id: "init".into(),
        client_request_id: "init-refresh".into(),
        instance_id: None,
        refresh_models: Some(true),
    })
    .await
    .unwrap();
    (host, dir, codex)
}

/// Makes `thread` an MCP caller with an active run.
pub(crate) fn active(host: &Host, thread: &ThreadId, kind: ThreadKind) -> Caller {
    let run = RunId::new(format!("run-{thread}"));
    host.inner.runtime.lock().unwrap().insert(
        thread.clone(),
        crate::core::Runtime {
            active_run: Some(run.clone()),
            session_alive: true,
            process_generation: 1,
            ..crate::core::Runtime::default()
        },
    );
    Caller {
        thread_id: thread.clone(),
        run_id: run,
        process_generation: 1,
        kind,
    }
}

/// Waits for a real launched thread's actor to bind its active run in runtime state,
/// avoiding clobbering `host.inner.runtime` with a synthetic `run_id` that races with
/// `actor::sync_runtime`.
async fn wait_for_active_caller(host: &Host, thread: &ThreadId, kind: ThreadKind) -> Caller {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(rt) = host.runtime_of(thread)
            && let Some(run_id) = rt.active_run
        {
            return Caller {
                thread_id: thread.clone(),
                run_id,
                process_generation: rt.process_generation,
                kind,
            };
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for active run on launched thread {thread}"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// A registered bot's own session thread, created the way the app creates bots, with a synthetic
/// run ([active]).
async fn bot_caller(host: &Host, key: &str) -> Caller {
    let thread = bot_thread(host, key).await;
    active(host, &thread, ThreadKind::Bot)
}

/// [bot_caller] whose run is real, bound by the bot's actor: a synthetic run is gone once the
/// actor handles any message (it syncs its runtime after each), such as a child's result while
/// the bot still spawns.
async fn running_bot_caller(host: &Host, key: &str) -> Caller {
    let thread = bot_thread(host, key).await;
    person_says(host, &thread, &format!("run-{key}"), "work").await;
    wait_for_active_caller(host, &thread, ThreadKind::Bot).await
}

/// A person's follow-up `text` to `thread`, under client request id `key`.
async fn person_says(host: &Host, thread: &ThreadId, key: &str, text: &str) {
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: format!("req-{key}"),
        client_request_id: format!("cid-{key}"),
        thread_id: thread.clone(),
        text: text.into(),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    })
    .await
    .expect("the person's message is accepted");
}

async fn bot_thread(host: &Host, key: &str) -> ThreadId {
    let reply = host
        .command(ClientFrame::CreateBot {
            runtime_mode: None,
            machine: None,
            req_id: format!("req-{key}"),
            client_request_id: format!("cid-{key}"),
            name: format!("Bot {key}"),
            purpose: "Test helper".into(),
            face: BotFace {
                shape: "circle".into(),
                color: "#225588".into(),
                goat: false,
            },
            model_selection: selection(),
            approved_fallbacks: None,
        })
        .await
        .expect("create bot");
    let bot = host.bot(&reply.bot_id.expect("bot id")).expect("bot");
    let card = host.inner.store.card(&bot.session_thread_id).unwrap();
    assert!(is_bot_work_caller(host, &card));
    bot.session_thread_id
}

/// A person's thread; with `bot_id` as a person's `start_thread` may set it on a user thread.
pub(crate) fn person_caller(
    host: &Host,
    dir: &std::path::Path,
    name: &str,
    bot_id: bool,
) -> Caller {
    let card = create_thread(
        host,
        Some(ThreadId::new(name)),
        NewThread {
            kind: ThreadKind::User,
            title: name.into(),
            bot_id: bot_id.then(|| host.bots_snapshot()[0].bot_id.clone()),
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
    assert!(
        !is_bot_work_caller(host, &card),
        "a card's botId alone is not a bot's thread"
    );
    active(host, &card.id, ThreadKind::User)
}

pub(crate) fn started_card(host: &Host, result: &SurfaceResult) -> ThreadCard {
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

#[tokio::test]
async fn requested_capabilities_are_captured_on_local_spawn_paths() {
    use goat2_contracts::bot::BotSessionCapabilities as Caps;
    let (host, dir) = make_host().await;
    let bot = running_bot_caller(&host, "capability-ceiling").await;
    // Six spawns below; the bot's default lane limit (4) would queue the later ones.
    let bot_id = crate::bot::registry::bot_of_thread(&host, &bot.thread_id)
        .unwrap()
        .bot_id;
    crate::bot::work_ledger::with(&host, |ledger| ledger.set_max_lanes(&bot_id, 8));
    let requested = Caps::INCOGNITO_CAPABILITIES;

    let mut start_args = start("start with a ceiling", None);
    start_args.capabilities = Some(requested);
    let started = started_card(&host, &host.thread_start(&bot, start_args).await);
    assert_eq!(
        crate::bot::capabilities::effective_thread_capabilities(&host, &started.id),
        requested
    );

    let task_args: TaskCreateArgs = serde_json::from_value(serde_json::json!({
        "task": "task with a ceiling", "capabilities": requested
    }))
    .unwrap();
    let task = started_card(&host, &host.task_create(&bot, task_args).await);
    assert_eq!(
        crate::bot::capabilities::effective_thread_capabilities(&host, &task.id),
        requested
    );

    let mut launch_args = launch("launch with a ceiling", dir.path(), None);
    launch_args.capabilities = Some(requested);
    let launched = started_card(&host, &host.thread_launch(&bot, launch_args).await);
    assert_eq!(
        crate::bot::capabilities::effective_thread_capabilities(&host, &launched.id),
        requested
    );
    let parent = crate::bot::registry::bot_of_thread(&host, &bot.thread_id).unwrap();
    crate::bot::registry::update_bot(&host, &parent.bot_id, |profile| {
        profile.capabilities = Some(Caps::NO_PERSONAL_CAPABILITIES)
    })
    .unwrap();
    // The bot's actor handles messages while the bot spawns: its children's results (this
    // narrowing restarts the sessions of children still starting, P0-01.8) or, here at a fixed
    // point, a person's message. The caller's run is the actor's own, so it outlives them.
    person_says(&host, &bot.thread_id, "mid-spawns", "keep going").await;
    let mut wider = start("cannot widen parent", None);
    wider.capabilities = Some(Caps::PERSONAL_CAPABILITIES);
    let child = started_card(&host, &host.thread_start(&bot, wider).await);
    let task_args: TaskCreateArgs = serde_json::from_value(serde_json::json!({
        "task": "task cannot widen parent", "capabilities": Caps::PERSONAL_CAPABILITIES
    }))
    .unwrap();
    let child_task = started_card(&host, &host.task_create(&bot, task_args).await);
    let mut launch_args = launch("launch cannot widen parent", dir.path(), None);
    launch_args.capabilities = Some(Caps::PERSONAL_CAPABILITIES);
    let child_launch = started_card(&host, &host.thread_launch(&bot, launch_args).await);
    let widened: Vec<_> = [
        ("thread.start", &child),
        ("task.create", &child_task),
        ("thread.launch", &child_launch),
    ]
    .into_iter()
    .filter_map(|(path, child)| {
        (crate::bot::capabilities::stored_spawn_ceiling(&host, &child.id)
            != Some(Caps::NO_PERSONAL_CAPABILITIES))
        .then_some(path)
    })
    .collect();
    assert!(
        widened.is_empty(),
        "spawn paths persisted a wider ceiling: {widened:?}"
    );
    for child in [&child, &child_task, &child_launch] {
        assert_eq!(
            crate::bot::capabilities::stored_spawn_ceiling(&host, &child.id),
            Some(Caps::NO_PERSONAL_CAPABILITIES)
        );
        assert_eq!(
            crate::bot::capabilities::effective_thread_capabilities(&host, &child.id),
            Caps::NO_PERSONAL_CAPABILITIES
        );
    }
    crate::bot::registry::update_bot(&host, &parent.bot_id, |profile| {
        profile.capabilities = Some(Caps::PERSONAL_CAPABILITIES)
    })
    .unwrap();
    for child in [&child, &child_task, &child_launch] {
        assert_eq!(
            crate::bot::capabilities::effective_thread_capabilities(&host, &child.id),
            Caps::NO_PERSONAL_CAPABILITIES,
            "spawned child widened after parent changed"
        );
    }
    host.shutdown().await;
}

fn start(task: &str, kind: Option<BotWorkKindKnown>) -> ThreadStartMcpInput {
    ThreadStartMcpInput {
        capabilities: None,
        bot_work_kind: kind,
        ..thread_start_input(task)
    }
}

pub(crate) fn launch(
    title: &str,
    cwd: &std::path::Path,
    kind: Option<BotWorkKindKnown>,
) -> ThreadLaunchArgs {
    ThreadLaunchArgs {
        capabilities: None,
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
        interaction_mode: None,
        attachments: None,
    }
}

#[test]
fn the_rule_takes_a_bots_kind_else_its_workspace_and_refuses_other_callers() {
    let (coding, general) = (BotWorkKindKnown::Coding, BotWorkKindKnown::General);
    for worktree in [false, true] {
        assert_eq!(
            bot_work_kind_for(true, Some(coding), worktree),
            Ok(Some(BotWorkKind::Coding))
        );
        assert_eq!(
            bot_work_kind_for(true, Some(general), worktree),
            Ok(Some(BotWorkKind::General))
        );
        assert_eq!(bot_work_kind_for(false, None, worktree), Ok(None));
        assert_eq!(
            bot_work_kind_for(false, Some(coding), worktree),
            Err(BOT_WORK_KIND_NOT_A_BOT)
        );
    }
    assert_eq!(
        bot_work_kind_for(true, None, true),
        Ok(Some(BotWorkKind::Coding))
    );
    assert_eq!(
        bot_work_kind_for(true, None, false),
        Ok(Some(BotWorkKind::General))
    );
}

#[tokio::test]
async fn thread_start_and_task_create_record_a_bots_kind_and_refuse_a_persons() {
    let (host, dir) = make_host().await;
    let bot = bot_caller(&host, "start").await;
    let person = person_caller(&host, dir.path(), "person-main", false);
    let posing = person_caller(&host, dir.path(), "person-with-bot-id", true);

    let coding = host
        .thread_start(&bot, start("fix the bug", Some(BotWorkKindKnown::Coding)))
        .await;
    let card = started_card(&host, &coding);
    assert_eq!(card.bot_work_kind, Some(BotWorkKind::Coding));
    assert!(card.bot_id.is_some(), "a bot's worker keeps its bot");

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
                capabilities: None,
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
                interaction_mode: None,
                attachments: None,
            },
        )
        .await;
    assert_eq!(
        started_card(&host, &task).bot_work_kind,
        Some(BotWorkKind::General)
    );

    // A person's thread, also one carrying a botId: nothing recorded; naming a kind is refused
    // and starts nothing.
    for (who, caller) in [("person", &person), ("botId", &posing)] {
        let plain = host.thread_start(caller, start("plain child", None)).await;
        assert_eq!(started_card(&host, &plain).bot_work_kind, None, "{who}");
        let before = host.inner.store.cards().len();
        refused_invalid(
            &host
                .thread_start(caller, start("sneaky", Some(BotWorkKindKnown::Coding)))
                .await,
        );
        assert_eq!(
            host.inner.store.cards().len(),
            before,
            "{who}: a refused start creates no thread"
        );
    }
}

/// Owner 2026-12-07: a bot's workers run on the bot's own model. A bot that names no target in
/// thread.start or task.create gets a child on its exact selection: instance, model and options
/// (no second model picker, no silent downgrade).
#[tokio::test]
async fn a_bots_workers_inherit_its_exact_model_selection() {
    let (host, _dir) = make_host().await;
    let with_effort = ModelSelection {
        options: Some(vec![goat2_contracts::ProviderOptionSelection {
            id: "reasoningEffort".into(),
            value: goat2_contracts::ProviderOptionSelectionValue::Text("xhigh".into()),
        }]),
        ..selection()
    };
    let reply = host
        .command(ClientFrame::CreateBot {
            runtime_mode: None,
            machine: None,
            req_id: "req-same".into(),
            client_request_id: "cid-same".into(),
            name: "Bot same".into(),
            purpose: "Test helper".into(),
            face: BotFace {
                shape: "circle".into(),
                color: "#225588".into(),
                goat: false,
            },
            model_selection: with_effort.clone(),
            approved_fallbacks: None,
        })
        .await
        .expect("create bot");
    let bot = host.bot(&reply.bot_id.expect("bot id")).expect("bot");
    let bot_card = host.inner.store.card(&bot.session_thread_id).unwrap();
    assert_eq!(bot_card.engine.model_selection, with_effort);
    let caller = active(&host, &bot.session_thread_id, ThreadKind::Bot);

    let started = host
        .thread_start(&caller, start("investigate the repo", None))
        .await;
    assert_eq!(
        started_card(&host, &started).engine.model_selection,
        with_effort,
        "thread.start without a target runs on the bot's model"
    );
    let task = host
        .task_create(
            &caller,
            TaskCreateArgs {
                task: "compare the two branches".into(),
                capabilities: None,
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
                bot_work_kind: None,
                interaction_mode: None,
                attachments: None,
            },
        )
        .await;
    assert_eq!(
        started_card(&host, &task).engine.model_selection,
        with_effort,
        "task.create without a target runs on the bot's model"
    );
}

#[tokio::test]
async fn thread_launch_records_a_bots_kind_and_refuses_a_persons() {
    let (host, dir) = make_host().await;
    let bot = bot_caller(&host, "launch").await;
    let person = person_caller(&host, dir.path(), "person-main", false);
    let posing = person_caller(&host, dir.path(), "person-with-bot-id", true);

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

    // A thread a bot launched is bot work: what it launches is classified the same way.
    // Wait for the launched thread's own real active run instead of overwriting runtime with a
    // synthetic run_id that races with the launched actor's `sync_runtime`.
    let launched = wait_for_active_caller(&host, &card.id, ThreadKind::User).await;
    let nested = host
        .thread_launch(
            &launched,
            launch("Nested", dir.path(), Some(BotWorkKindKnown::Coding)),
        )
        .await;
    assert_eq!(
        started_card(&host, &nested).bot_work_kind,
        Some(BotWorkKind::Coding)
    );
    let nested = host
        .thread_launch(&launched, launch("Nested 2", dir.path(), None))
        .await;
    assert_eq!(
        started_card(&host, &nested).bot_work_kind,
        Some(BotWorkKind::General)
    );

    for (who, caller) in [("person", &person), ("botId", &posing)] {
        let plain = host
            .thread_launch(caller, launch("Mine", dir.path(), None))
            .await;
        assert_eq!(started_card(&host, &plain).bot_work_kind, None, "{who}");
        let before = host.inner.store.cards().len();
        refused_invalid(
            &host
                .thread_launch(
                    caller,
                    launch("Sneaky", dir.path(), Some(BotWorkKindKnown::Coding)),
                )
                .await,
        );
        assert_eq!(
            host.inner.store.cards().len(),
            before,
            "{who}: a refused launch creates no thread"
        );
    }
}

fn peer_launch(
    dir: &std::path::Path,
    n: &str,
    key: Option<&str>,
    kind: Option<BotWorkKindKnown>,
) -> PeerRpcRequest {
    PeerRpcRequest {
        brain_fence: None,
        req_id: format!("rpc-{n}"),
        body: PeerRpcBody::LaunchThread {
            caller_thread_id: ThreadId::new("thr_origin_bot"),
            caller_runtime_mode: RuntimeMode::FullAccess,
            correlation_id: format!("corr-{n}"),
            work_kind: RemoteWorkKind::Launch,
            title: format!("Remote work {n}"),
            project_id: None,
            cwd: Some(dir.display().to_string()),
            scratch: None,
            model_selection: Some(selection()),
            fallback_model_selection: None,
            runtime_mode: Some(RuntimeMode::FullAccess),
            workspace_strategy: None,
            message: None,
            notify_on_completion: false,
            report_delivery: ReportDeliveryMode::None,
            client_request_id: key.map(str::to_owned),
            caller_thread_title: None,
            launched_by: None,
            bot_work_kind: kind,
            interaction_mode: None,
            grant: None,
            attachments: Vec::new(),
        },
    }
}

#[tokio::test]
async fn a_peers_launch_records_the_kind_its_origin_sent_and_a_key_binds_it() {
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
            peer_launch(dir.path(), &n.to_string(), None, kind),
        )
        .await;
        assert!(reply.ok, "{reply:?}");
        let id = reply
            .value
            .as_ref()
            .and_then(|v| v["threadId"].as_str())
            .unwrap();
        let card = host.inner.store.card(&ThreadId::new(id)).unwrap();
        // A kind the origin recorded makes the new thread bot work for what it starts in turn.
        assert_eq!(is_bot_work_caller(&host, &card), kind.is_some());
        kinds.push(card.bot_work_kind);
    }
    assert_eq!(
        kinds,
        [Some(BotWorkKind::Coding), Some(BotWorkKind::General), None]
    );

    // A key reused with the same kind replays; with another kind (or none) it is a mismatch.
    let keyed = |kind| peer_launch(dir.path(), "keyed", Some("key-1"), kind);
    let first = handle_peer_rpc(&host, &peer, keyed(Some(BotWorkKindKnown::Coding))).await;
    assert!(first.ok, "{first:?}");
    let replay = handle_peer_rpc(&host, &peer, keyed(Some(BotWorkKindKnown::Coding))).await;
    assert!(replay.ok, "{replay:?}");
    assert_eq!(
        replay.value.as_ref().unwrap()["threadId"],
        first.value.as_ref().unwrap()["threadId"]
    );
    for other in [Some(BotWorkKindKnown::General), None] {
        let reply = handle_peer_rpc(&host, &peer, keyed(other)).await;
        assert!(!reply.ok, "{other:?}: {reply:?}");
        assert!(
            format!("{reply:?}").contains("idempotency_mismatch"),
            "{reply:?}"
        );
    }
}

/// A bot's channel conversation (as the Slack runtime makes it: a `kind: bot` thread whose parent
/// is the same bot's session thread) launches bot work; the same shape naming another bot's
/// session as parent does not.
#[tokio::test]
async fn a_bots_channel_conversation_launches_bot_work_and_a_mismatched_one_does_not() {
    use goat2_contracts::{ItemId, ParentRef};
    let (host, dir) = make_host().await;
    let bot = bot_caller(&host, "channel").await;
    let bot_id = host
        .inner
        .store
        .card(&bot.thread_id)
        .unwrap()
        .bot_id
        .unwrap();
    let conversation = |id: &str, bot_id: BotId| {
        create_thread(
            &host,
            Some(ThreadId::new(id)),
            NewThread {
                kind: ThreadKind::Bot,
                title: "Slack: hi".into(),
                bot_id: Some(bot_id),
                parent: Some(ParentRef {
                    thread_id: bot.thread_id.clone(),
                    by_item_id: ItemId::new(format!("slack-{id}")),
                    wake_policy: Default::default(),
                }),
                launched_by: None,
                bot_work_kind: None,
                side_chat_of: None,
                engine: engine_config(
                    &selection(),
                    RuntimeMode::FullAccess,
                    dir.path().display().to_string(),
                ),
                project_id: None,
            },
        )
        .unwrap()
    };
    let slack = conversation("thr_slack_a", bot_id);
    assert!(is_bot_work_caller(&host, &slack));
    let caller = active(&host, &slack.id, ThreadKind::Bot);
    let coding = host
        .thread_launch(
            &caller,
            launch("Fix from Slack", dir.path(), Some(BotWorkKindKnown::Coding)),
        )
        .await;
    assert_eq!(
        started_card(&host, &coding).bot_work_kind,
        Some(BotWorkKind::Coding)
    );

    let forged = conversation("thr_slack_b", BotId::new("another-bot"));
    assert!(!is_bot_work_caller(&host, &forged));
    let caller = active(&host, &forged.id, ThreadKind::Bot);
    refused_invalid(
        &host
            .thread_launch(
                &caller,
                launch("Sneaky", dir.path(), Some(BotWorkKindKnown::Coding)),
            )
            .await,
    );
}
