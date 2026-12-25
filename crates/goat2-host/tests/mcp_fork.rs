// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    EngineDriver, EngineRef, EngineTurnRef, FollowUpMode, LogEvent, NativeRefStrength,
    ProviderCapabilities, RunAccepted, RunFinished, RunId, RunOutcome, RunStarted, ThreadCard,
    ThreadCreated, ThreadId, ThreadKind,
};
use goat2_host::api::{
    Caller, McpHost, SurfaceResult, ThreadForkArgs, ThreadMergeBackArgs, WsHost,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};

struct Harness {
    _dir: tempfile::TempDir,
    host: Host,
    fake: FakeEngine,
    source: ThreadId,
}

async fn harness() -> Harness {
    harness_with_script(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    })
    .await
}

async fn harness_with_script(script: FakeScript) -> Harness {
    harness_with_ceiling(script, None).await
}

async fn harness_with_ceiling(
    script: FakeScript,
    ceiling: Option<goat2_contracts::bot::BotSessionCapabilities>,
) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let fake = FakeEngine::new(script);
    let mut caps: ProviderCapabilities = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/provider_capabilities/example.json"
    ))
    .unwrap();
    caps.identity.native_thread_ids = NativeRefStrength::Strong;
    caps.identity.native_turn_ids = NativeRefStrength::Strong;
    caps.threads.can_fork_thread = true;
    caps.threads.can_fork_from_turn = true;
    caps.context.accepts_synthetic_user_context = true;
    caps.context.can_consume_handoff_summaries = true;
    caps.context.supports_full_thread_handoff = true;
    fake.set_fork_capabilities(caps);
    let card: ThreadCard = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    let source = ThreadId::new("fork-source");
    store
        .create(
            &source,
            ThreadCreated {
                capability_ceiling: ceiling,
                kind: ThreadKind::User,
                title: "source".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let source_ref = EngineRef {
        driver: EngineDriver::Codex,
        id: "native-source".into(),
    };
    store
        .append(
            &source,
            vec![
                LogEvent::RunStarted(RunStarted {
                    run_id: RunId::new("run"),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: Some(source_ref),
                }),
                LogEvent::RunAccepted(RunAccepted {
                    run_id: RunId::new("run"),
                    engine_turn_ref: Some(EngineTurnRef {
                        driver: EngineDriver::Codex,
                        id: "turn".into(),
                    }),
                    actual_execution: None,
                }),
                LogEvent::ItemCompleted(Box::new(goat2_contracts::ItemCompleted {
                    run_id: RunId::new("run"),
                    item: goat2_contracts::TurnItem {
                        id: goat2_contracts::ItemId::new("source-item"),
                        thread_id: source.clone(),
                        run_id: Some(RunId::new("run")),
                        provider_thread_id: None,
                        provider_turn_id: None,
                        native_item_ref: None,
                        parent_item_id: None,
                        ordinal: 0,
                        status: goat2_contracts::TurnItemStatus::Completed,
                        title: None,
                        started_at: None,
                        completed_at: None,
                        updated_at: "2026-01-01T00:00:00Z".into(),
                        body: goat2_contracts::TurnItemBody::UserMessage {
                            created_by: goat2_contracts::Actor::User,
                            creation_source: goat2_contracts::CreationSource::Web,
                            message_id: goat2_contracts::MessageId::new("source-message"),
                            sender_thread_id: None,
                            input_intent: goat2_contracts::UserMessageInputIntent::TurnStart,
                            text: "distinct source history".into(),
                            attachments: vec![],
                        },
                    },
                    engine_locator: None,
                    blob: None,
                    full_item: None,
                })),
                LogEvent::RunFinished(RunFinished {
                    run_id: RunId::new("run"),
                    outcome: RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
            ],
        )
        .unwrap();
    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        max_children: goat2_contracts::limits::MAX_CHILDREN_PER_BOT,
        ..HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into())
    };
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store, Arc::new(fake.clone()), stall).unwrap();
    host.start(&[]).await.unwrap();
    Harness {
        _dir: dir,
        host,
        fake,
        source,
    }
}

#[tokio::test]
async fn fork_cannot_widen_the_callers_persisted_capabilities() {
    use goat2_contracts::bot::BotSessionCapabilities as Caps;
    let t = harness_with_ceiling(
        FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        },
        Some(Caps::INCOGNITO_CAPABILITIES),
    )
    .await;
    t.fake.set_fork_result(Ok(EngineRef {
        driver: EngineDriver::Codex,
        id: "restricted-native-target".into(),
    }));
    let who = live_caller(&t, &t.source).await;
    let mut args = fork_args("restricted-fork");
    args.capabilities = Some(Caps::PERSONAL_CAPABILITIES);
    let result = value(t.host.mcp().thread_fork(&who, args).await);
    let fork = ThreadId::new(result["threadId"].as_str().unwrap());
    assert_eq!(
        goat2_host::bot::capabilities::effective_thread_capabilities(&t.host, &fork),
        Caps::INCOGNITO_CAPABILITIES
    );
    let lines = t.host.store().read_after(&fork, 0).unwrap();
    let ceiling = lines.iter().find_map(|line| match &line.event {
        LogEvent::ThreadCreated(created) => created.capability_ceiling,
        _ => None,
    });
    assert_eq!(
        ceiling,
        Some(Caps::INCOGNITO_CAPABILITIES),
        "the fork must persist its parent's ceiling"
    );
    t.host.shutdown().await;
}

async fn live_caller(t: &Harness, id: &ThreadId) -> Caller {
    let frame = serde_json::from_value(serde_json::json!({
        "type":"send_input", "reqId":"live", "clientRequestId":format!("live-{id}"),
        "threadId":id, "text":"go", "mode":"followup"
    }))
    .unwrap();
    t.host.command(frame).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let token = t.fake.calls().into_iter().find_map(|call| match call {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if &thread_id == id => Some(mcp_token),
                _ => None,
            });
            if let Some(grant) = token.as_deref().and_then(|token| t.host.mcp().grant(token))
                && let Ok(caller) = t.host.mcp().caller(&grant).await
            {
                break caller;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap()
}

fn caller(id: &ThreadId) -> Caller {
    Caller {
        process_generation: 1,
        thread_id: id.clone(),
        run_id: RunId::new("run"),
        kind: ThreadKind::User,
    }
}
fn fork_args(key: &str) -> ThreadForkArgs {
    ThreadForkArgs {
        capabilities: None,
        thread_id: None,
        source_point: goat2_host::api::MergeBackSourcePoint::LatestStable,
        title: None,
        workspace: None,
        client_request_id: key.into(),
    }
}
fn value(result: SurfaceResult) -> serde_json::Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected success: {other:?}"),
    }
}

#[tokio::test]
async fn fork_accepts_latest_stable_and_explicit_run() {
    let t = harness().await;
    t.fake.set_fork_result(Ok(EngineRef {
        driver: EngineDriver::Codex,
        id: "native-target".into(),
    }));
    let who = live_caller(&t, &t.source).await;
    let latest = value(
        tokio::time::timeout(
            Duration::from_secs(10),
            t.host.mcp().thread_fork(&who, fork_args("latest")),
        )
        .await
        .unwrap(),
    );
    let mut explicit = fork_args("explicit");
    explicit.source_point = goat2_host::api::MergeBackSourcePoint::Run {
        run_id: "run".into(),
    };
    explicit.title = Some("  Example fork  ".into());
    explicit.capabilities =
        Some(goat2_contracts::bot::BotSessionCapabilities::INCOGNITO_CAPABILITIES);
    let run = value(t.host.mcp().thread_fork(&who, explicit).await);
    assert_ne!(latest["threadId"], run["threadId"]);
    // Stored trimmed, as v1's TrimmedNonEmptyString decodes it.
    let fork = ThreadId::new(run["threadId"].as_str().unwrap());
    assert_eq!(t.host.store().card(&fork).unwrap().title, "Example fork");
    assert_eq!(
        goat2_host::bot::capabilities::effective_thread_capabilities(&t.host, &fork),
        goat2_contracts::bot::BotSessionCapabilities::INCOGNITO_CAPABILITIES
    );
    let mut missing = fork_args("missing");
    missing.source_point = goat2_host::api::MergeBackSourcePoint::Run {
        run_id: "missing".into(),
    };
    assert!(matches!(
        t.host.mcp().thread_fork(&who, missing).await,
        SurfaceResult::Error { .. }
    ));
}

#[tokio::test]
async fn fork_scope_replay_and_caller_key_namespace() {
    let t = harness().await;
    t.fake.set_fork_result(Ok(EngineRef {
        driver: EngineDriver::Codex,
        id: "native-target".into(),
    }));
    let caller = live_caller(&t, &t.source).await;
    let before = t.host.store().cards().len();
    let first = value(t.host.mcp().thread_fork(&caller, fork_args("shared")).await);
    let second = value(t.host.mcp().thread_fork(&caller, fork_args("shared")).await);
    assert_eq!(first["threadId"], second["threadId"]);
    assert_eq!(t.host.store().cards().len(), before + 1);
    assert!(first["threadId"].as_str().is_some());
    let fork_id = ThreadId::new(first["threadId"].as_str().unwrap());
    assert_eq!(
        t.host
            .store()
            .card(&fork_id)
            .unwrap()
            .parent
            .unwrap()
            .thread_id,
        t.source
    );
    let lines = t.host.store().read_after(&t.source, 0).unwrap();
    assert_eq!(lines.iter().filter(|line| matches!(&line.event, LogEvent::ChildStarted(event) if event.child_thread_id == fork_id)).count(), 1);
    let mut different_source = fork_args("shared");
    different_source.thread_id = Some(fork_id.clone());
    match t.host.mcp().thread_fork(&caller, different_source).await {
        SurfaceResult::Error { error } => assert_eq!(error.reason, "idempotency_conflict"),
        other => panic!("expected conflict: {other:?}"),
    }
    match t
        .host
        .mcp()
        .thread_fork(&live_caller(&t, &fork_id).await, fork_args("worker"))
        .await
    {
        SurfaceResult::Error { error } => assert_eq!(error.reason, "not_allowed"),
        other => panic!("expected worker refusal: {other:?}"),
    }
    let stranger = caller_for("stranger");
    let mut args = fork_args("shared");
    args.thread_id = Some(t.source.clone());
    assert_eq!(
        t.host
            .mcp()
            .authorize_thread_fork(&stranger, &args)
            .await
            .unwrap_err()
            .reason,
        "not_your_child"
    );
    // A second caller can fork its own finished source using the same client key.
    let card = t.host.store().card(&t.source).unwrap();
    let source2 = ThreadId::new("source-two");
    t.host
        .store()
        .create(
            &source2,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "other".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    t.host
        .store()
        .append(
            &source2,
            vec![
                LogEvent::RunStarted(RunStarted {
                    run_id: RunId::new("run"),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: Some(EngineRef {
                        driver: EngineDriver::Codex,
                        id: "native-source-two".into(),
                    }),
                }),
                LogEvent::RunFinished(RunFinished {
                    run_id: RunId::new("run"),
                    outcome: RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
            ],
        )
        .unwrap();
    let other = value(
        t.host
            .mcp()
            .thread_fork(&live_caller(&t, &source2).await, fork_args("shared"))
            .await,
    );
    assert_ne!(first["threadId"], other["threadId"]);
}
fn caller_for(id: &str) -> Caller {
    caller(&ThreadId::new(id))
}

#[tokio::test]
async fn merge_back_scope_and_acceptance() {
    let t = harness().await;
    let target = t.source.clone();
    let card = t.host.store().card(&target).unwrap();
    let child = ThreadId::new("child");
    t.host
        .store()
        .create(
            &child,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "child".into(),
                project_id: card.project_id.clone(),
                bot_id: None,
                parent: Some(goat2_contracts::ParentRef {
                    thread_id: target.clone(),
                    by_item_id: "item".into(),
                    wake_policy: Default::default(),
                }),
                launched_by: None,
                side_chat_of: None,
                forked_from: Some(goat2_contracts::ForkedFrom {
                    thread_id: target.clone(),
                    epoch: Some(card.epoch.clone()),
                    seq: card.applied_seq,
                    run_id: None,
                }),
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card.engine.clone(),
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    t.host
        .store()
        .append(
            &child,
            vec![
                LogEvent::RunStarted(RunStarted {
                    run_id: "finished".into(),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::RunFinished(RunFinished {
                    run_id: "finished".into(),
                    outcome: RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
            ],
        )
        .unwrap();
    let stranger = ThreadId::new("unrelated");
    t.host
        .store()
        .create(
            &stranger,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "unrelated".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let who = live_caller(&t, &target).await;
    let mut args = ThreadMergeBackArgs {
        source_thread_id: Some(child),
        target_thread_id: stranger,
        source_point: goat2_host::api::MergeBackSourcePoint::Run {
            run_id: "finished".into(),
        },
        client_request_id: "merge".into(),
    };
    assert_eq!(
        t.host
            .mcp()
            .authorize_thread_merge_back(&who, &args)
            .await
            .unwrap_err()
            .reason,
        "not_your_child"
    );
    args.target_thread_id = target.clone();
    let merged = value(
        tokio::time::timeout(
            Duration::from_secs(10),
            t.host.mcp().thread_merge_back(&who, args.clone()),
        )
        .await
        .unwrap(),
    );
    assert_eq!(merged["threadId"], target.as_str());
    assert!(merged["inputId"].as_str().is_some(), "{merged}");
    args.client_request_id = "ended-merge".into();
    let ended = Caller {
        run_id: "ended".into(),
        ..who
    };
    match t.host.mcp().thread_merge_back(&ended, args).await {
        goat2_host::api::SurfaceResult::Error { error } => {
            assert_eq!(error.reason, "no_active_run")
        }
        other => panic!("ended caller must be refused: {other:?}"),
    }
}

#[tokio::test]
async fn merge_back_to_child_refuses_ended_caller() {
    let t = harness().await;
    let parent = t.source.clone();
    let card = t.host.store().card(&parent).unwrap();
    let target = ThreadId::new("merge-child-target");
    let source = ThreadId::new("merge-child-source");
    let created = |forked_from| ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: "child".into(),
        project_id: None,
        bot_id: None,
        parent: Some(goat2_contracts::ParentRef {
            thread_id: parent.clone(),
            by_item_id: "item".into(),
            wake_policy: Default::default(),
        }),
        launched_by: None,
        side_chat_of: None,
        forked_from,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: card.engine.clone(),
        follow_up_mode: FollowUpMode::Followup,
        bot_work_kind: None,
        google_workspace_connectors: None,
    };
    t.host.store().create(&target, created(None)).unwrap();
    let target_card = t.host.store().card(&target).unwrap();
    t.host
        .store()
        .create(
            &source,
            created(Some(goat2_contracts::ForkedFrom {
                thread_id: target.clone(),
                epoch: Some(target_card.epoch),
                seq: target_card.applied_seq,
                run_id: None,
            })),
        )
        .unwrap();
    t.host
        .store()
        .append(
            &source,
            vec![
                LogEvent::RunStarted(RunStarted {
                    run_id: "finished".into(),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::RunFinished(RunFinished {
                    run_id: "finished".into(),
                    outcome: RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
            ],
        )
        .unwrap();
    let caller = live_caller(&t, &parent).await;
    assert!(t.fake.finish_turn(&parent, "done"));
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if t.host.store().read_after(&parent, 0).unwrap().iter().any(|line| matches!(&line.event, LogEvent::RunFinished(done) if done.run_id == caller.run_id)) { break; }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }).await.unwrap();
    let args = ThreadMergeBackArgs {
        source_thread_id: Some(source),
        target_thread_id: target.clone(),
        source_point: goat2_host::api::MergeBackSourcePoint::Run {
            run_id: "finished".into(),
        },
        client_request_id: "ended-to-child".into(),
    };
    t.host
        .mcp()
        .authorize_thread_merge_back(&caller, &args)
        .await
        .unwrap();
    match t.host.mcp().thread_merge_back(&caller, args).await {
        SurfaceResult::Error { error } => assert_eq!(error.reason, "no_active_run"),
        other => panic!("ended caller must be refused: {other:?}"),
    }
    assert!(!t.host.store().read_after(&target, 0).unwrap().iter().any(|line| matches!(
        &line.event, LogEvent::InputAccepted(input) if input.kind == Some(goat2_contracts::InputKind::MergeBack)
    )));
    t.host.shutdown().await;
}

#[tokio::test]
async fn fork_caps_runtime_mode_at_callers_mode() {
    use goat2_contracts::RuntimeMode;
    let t = harness().await;
    t.fake.set_fork_result(Ok(EngineRef {
        driver: EngineDriver::Codex,
        id: "native-target-mode".into(),
    }));
    let parent = ThreadId::new("limited-parent");
    let source = ThreadId::new("unlimited-child");
    let mut engine = t.host.store().card(&t.source).unwrap().engine;
    engine.runtime_mode = RuntimeMode::ApprovalRequired;
    let created = ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: "parent".into(),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: engine.clone(),
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    };
    t.host.store().create(&parent, created).unwrap();
    engine.runtime_mode = RuntimeMode::FullAccess;
    t.host
        .store()
        .create(
            &source,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::Worker,
                title: "source".into(),
                project_id: None,
                bot_id: None,
                parent: Some(goat2_contracts::ParentRef {
                    thread_id: parent.clone(),
                    by_item_id: "item".into(),
                    wake_policy: Default::default(),
                }),
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    t.host
        .store()
        .append(
            &source,
            vec![
                LogEvent::RunStarted(RunStarted {
                    run_id: "run".into(),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: Some(EngineRef {
                        driver: EngineDriver::Codex,
                        id: "native-child".into(),
                    }),
                }),
                LogEvent::RunFinished(RunFinished {
                    run_id: "run".into(),
                    outcome: RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
            ],
        )
        .unwrap();
    let mut args = fork_args("limited");
    args.thread_id = Some(source);
    let fork = value(
        t.host
            .mcp()
            .thread_fork(&live_caller(&t, &parent).await, args)
            .await,
    );
    let target = ThreadId::new(fork["threadId"].as_str().unwrap());
    assert_eq!(
        t.host.store().card(&target).unwrap().engine.runtime_mode,
        RuntimeMode::ApprovalRequired
    );
}

#[tokio::test]
async fn fork_refuses_when_four_children_are_busy() {
    let t = harness_with_script(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    })
    .await;
    t.fake.set_fork_result(Ok(EngineRef {
        driver: EngineDriver::Codex,
        id: "native-budget".into(),
    }));
    let who = live_caller(&t, &t.source).await;
    for i in 0..4 {
        let child = value(
            t.host
                .mcp()
                .thread_fork(&who, fork_args(&format!("child-{i}")))
                .await,
        );
        let frame = serde_json::from_value(serde_json::json!({
            "type":"send_input", "reqId":"r", "clientRequestId":format!("input-{i}"),
            "threadId":child["threadId"], "text":"work", "mode":"followup"
        }))
        .unwrap();
        t.host.command(frame).await.unwrap();
    }
    let before = t.host.store().cards().len();
    match t.host.mcp().thread_fork(&who, fork_args("overflow")).await {
        SurfaceResult::Error { error } => assert_eq!(error.reason, "child_budget"),
        other => panic!("expected child budget refusal: {other:?}"),
    }
    assert_eq!(t.host.store().cards().len(), before);
}

#[tokio::test]
async fn fork_from_ended_run_has_no_effect() {
    let t = harness().await;
    let who = live_caller(&t, &t.source).await;
    let ended = Caller {
        run_id: "run:ended".into(),
        ..who
    };
    let before = t.host.store().cards().len();
    match t.host.mcp().thread_fork(&ended, fork_args("ended")).await {
        SurfaceResult::Error { error } => assert_eq!(error.reason, "no_active_run"),
        other => panic!("expected ended run refusal: {other:?}"),
    }
    assert_eq!(t.host.store().cards().len(), before);
}
