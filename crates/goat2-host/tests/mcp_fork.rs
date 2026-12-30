// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

#[path = "support/fork.rs"]
mod fork;
use fork::{
    Harness, codex_ref, completed, fork_engine, seed_source, source_thread, started, user_thread,
};
use goat2_contracts::{
    FollowUpMode, ForkedFrom, LogEvent, ParentRef, RunId, ThreadCard, ThreadCreated, ThreadId,
    ThreadKind,
};
use goat2_host::api::{
    Caller, McpHost, SurfaceResult, ThreadForkArgs, ThreadMergeBackArgs, WsHost,
};
use goat2_host::core::HostOptions;
use goat2_host::engine::fake::{FakeCall, FakeScript};
use goat2_host::store::LaneAStore;
use std::sync::Arc;
use std::time::Duration;

async fn harness() -> Harness {
    harness_with_ceiling(None).await
}

async fn harness_with_ceiling(
    ceiling: Option<goat2_contracts::bot::BotSessionCapabilities>,
) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let fake = fork_engine(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let source = seed_source(
        &store,
        ThreadCreated {
            capability_ceiling: ceiling,
            ..source_thread()
        },
    );
    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        max_children: 4,
        ..HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into())
    };
    Harness::start(dir, opts, Arc::new(store), fake, source).await
}

#[tokio::test]
async fn fork_cannot_widen_the_callers_persisted_capabilities() {
    use goat2_contracts::bot::BotSessionCapabilities as Caps;
    let t = harness_with_ceiling(Some(Caps::INCOGNITO_CAPABILITIES)).await;
    t.native_target("restricted-native-target");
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
    t.native_target("native-target");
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
    assert_eq!(t.card(&fork).title, "Example fork");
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
    t.native_target("native-target");
    let caller = live_caller(&t, &t.source).await;
    let before = t.host.store().cards().len();
    let first = value(t.host.mcp().thread_fork(&caller, fork_args("shared")).await);
    let second = value(t.host.mcp().thread_fork(&caller, fork_args("shared")).await);
    assert_eq!(first["threadId"], second["threadId"]);
    assert_eq!(t.host.store().cards().len(), before + 1);
    assert!(first["threadId"].as_str().is_some());
    let fork_id = ThreadId::new(first["threadId"].as_str().unwrap());
    assert_eq!(t.card(&fork_id).parent.unwrap().thread_id, t.source);
    t.assert_child_started_once(&fork_id);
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
    let card = t.card(&t.source);
    let source2 = ThreadId::new("source-two");
    t.host
        .store()
        .create(&source2, user_thread("other", card.engine))
        .unwrap();
    append_finished_run(&t, &source2, "run", Some("native-source-two"));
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

fn append_finished_run(t: &Harness, id: &ThreadId, run: &str, native: Option<&str>) {
    t.host
        .store()
        .append(
            id,
            vec![started(run, 1, native.map(codex_ref)), completed(run)],
        )
        .unwrap();
}

fn parent_ref(id: &ThreadId) -> ParentRef {
    ParentRef {
        thread_id: id.clone(),
        by_item_id: "item".into(),
        wake_policy: Default::default(),
    }
}

fn lineage(id: &ThreadId, card: &ThreadCard) -> ForkedFrom {
    ForkedFrom {
        thread_id: id.clone(),
        epoch: Some(card.epoch.clone()),
        seq: card.applied_seq,
        run_id: None,
    }
}

fn assert_ended_caller_refused(result: SurfaceResult) {
    match result {
        SurfaceResult::Error { error } => assert_eq!(error.reason, "no_active_run"),
        other => panic!("ended caller must be refused: {other:?}"),
    }
}

#[tokio::test]
async fn merge_back_scope_and_acceptance() {
    let t = harness().await;
    let target = t.source.clone();
    let card = t.card(&target);
    let child = ThreadId::new("child");
    let created = ThreadCreated {
        project_id: card.project_id.clone(),
        parent: Some(parent_ref(&target)),
        forked_from: Some(lineage(&target, &card)),
        ..user_thread("child", card.engine.clone())
    };
    t.host.store().create(&child, created).unwrap();
    append_finished_run(&t, &child, "finished", None);
    let stranger = ThreadId::new("unrelated");
    t.host
        .store()
        .create(&stranger, user_thread("unrelated", card.engine))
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
    assert_ended_caller_refused(t.host.mcp().thread_merge_back(&ended, args).await);
}

#[tokio::test]
async fn merge_back_to_child_refuses_ended_caller() {
    let t = harness().await;
    let parent = t.source.clone();
    let card = t.card(&parent);
    let target = ThreadId::new("merge-child-target");
    let source = ThreadId::new("merge-child-source");
    let created = |forked_from| ThreadCreated {
        parent: Some(parent_ref(&parent)),
        forked_from,
        follow_up_mode: FollowUpMode::Followup,
        ..user_thread("child", card.engine.clone())
    };
    t.host.store().create(&target, created(None)).unwrap();
    let target_card = t.card(&target);
    t.host
        .store()
        .create(&source, created(Some(lineage(&target, &target_card))))
        .unwrap();
    append_finished_run(&t, &source, "finished", None);
    let caller = live_caller(&t, &parent).await;
    assert!(t.fake.finish_turn(&parent, "done"));
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let lines = t.host.store().read_after(&parent, 0).unwrap();
            if lines.iter().any(|line| {
                matches!(&line.event, LogEvent::RunFinished(done) if done.run_id == caller.run_id)
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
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
    assert_ended_caller_refused(t.host.mcp().thread_merge_back(&caller, args).await);
    let lines = t.host.store().read_after(&target, 0).unwrap();
    assert!(!lines.iter().any(|line| {
        matches!(&line.event, LogEvent::InputAccepted(input)
            if input.kind == Some(goat2_contracts::InputKind::MergeBack))
    }));
    t.host.shutdown().await;
}

#[tokio::test]
async fn fork_caps_runtime_mode_at_callers_mode() {
    use goat2_contracts::RuntimeMode;
    let t = harness().await;
    t.native_target("native-target-mode");
    let parent = ThreadId::new("limited-parent");
    let source = ThreadId::new("unlimited-child");
    let mut engine = t.card(&t.source).engine;
    engine.runtime_mode = RuntimeMode::ApprovalRequired;
    t.host
        .store()
        .create(&parent, user_thread("parent", engine.clone()))
        .unwrap();
    engine.runtime_mode = RuntimeMode::FullAccess;
    let worker = ThreadCreated {
        kind: ThreadKind::Worker,
        parent: Some(parent_ref(&parent)),
        ..user_thread("source", engine)
    };
    t.host.store().create(&source, worker).unwrap();
    append_finished_run(&t, &source, "run", Some("native-child"));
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
        t.card(&target).engine.runtime_mode,
        RuntimeMode::ApprovalRequired
    );
}

#[tokio::test]
async fn fork_refuses_when_four_children_are_busy() {
    let t = harness().await;
    t.native_target("native-budget");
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
