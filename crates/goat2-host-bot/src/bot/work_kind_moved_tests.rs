//! Moved from goat2-host-core `core::bot_work_kind_tests` with the helpers it uses (it needs the bot
//! work ledger, which lives in this crate). S1b: the host records `botWorkKind` on threads a bot's thread starts (`thread.start`,
//! `task.create`, `thread.launch`, a peer's `launch_thread`), refuses it from other callers
//! (also a person's thread that carries a `botId`), and leaves people's threads unclassified.
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    BotFace, BotWorkKindKnown, ClientFrame, MachineRef, ModelSelection, ProviderProbeResult,
    ServerProviderAuth, ServerProviderAuthStatus, ServerProviderModel, ServerProviderState,
    ThreadCard, ThreadId, ThreadKind,
};

use crate::api::{
    Caller, McpHost, SurfaceResult, TaskCreateArgs, ThreadLaunchArgs, ThreadStartMcpInput, WsHost,
    thread_start_input,
};
use crate::core::commands::is_bot_work_caller;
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
async fn make_host_with(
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
    opts.bot_runtime = Some(crate::BotService::FACTORY);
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
        auth: ServerProviderAuth::with_status(ServerProviderAuthStatus::Authenticated),
        models: vec![
            serde_json::from_value::<ServerProviderModel>(serde_json::json!({
                "slug": MODEL, "name": MODEL, "isCustom": false,
                "supportsTextGeneration": true
            }))
            .unwrap(),
        ],
        catalog_freshness: None,
        catalog_fetched_at: None,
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
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait loop (moved verbatim from goat2-host-core)
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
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
    let card = host.store().card(&bot.session_thread_id).unwrap();
    assert!(is_bot_work_caller(host, &card));
    bot.session_thread_id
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
    host.store().card(&ThreadId::new(id)).expect("started card")
}

fn start(task: &str, kind: Option<BotWorkKindKnown>) -> ThreadStartMcpInput {
    ThreadStartMcpInput {
        capabilities: None,
        bot_work_kind: kind,
        ..thread_start_input(task)
    }
}

fn launch(title: &str, cwd: &std::path::Path, kind: Option<BotWorkKindKnown>) -> ThreadLaunchArgs {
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
