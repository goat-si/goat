//! End-to-end integration tests for Lane O2:
//! - B3: Durable receipts for side-effectful non-input UI commands across host restart
//! - B6: Startup & retry reconciliation for active prior-boot merge-back receipts
//! - B5: Child-completion wake queue priority, coalescing, and queue mutation guards
//! - C2: Fail-closed atomic `promote_to_steer` refusal with zero `InputChanged` events

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::{path::Path, sync::Arc, time::Duration};

use goat2_contracts::{
    ClientFrame, InputKind, InputMode, InputSource, LogEvent, ModelSelection, ProjectText,
    ThreadId, ThreadKind, ThreadStartMcpInput,
};
use goat2_host::{
    api::{Caller, McpHost, SurfaceResult, WsHost},
    core::{Host, HostOptions},
    engine::fake::{FakeCall, FakeEngine, FakeScript},
    projects::{Projects, ProjectsOptions},
    stall::StallRecorder,
    store::LaneAStore,
};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};

fn test_model() -> ModelSelection {
    ModelSelection {
        instance_id: "codex".into(),
        model: "test-model".into(),
        options: None,
    }
}

async fn open_host(data_dir: &Path, generation: u64, fake: FakeEngine, default_cwd: &Path) -> Host {
    let (store, report) = LaneAStore::open(data_dir).unwrap();
    let mut opts = HostOptions::new(
        data_dir.to_path_buf(),
        generation,
        "ui-token".into(),
        default_cwd.display().to_string(),
    );
    opts.child_coalesce = Duration::from_millis(40);
    opts.collect_window = Duration::from_millis(40);
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake),
        StallRecorder::open(data_dir).unwrap(),
    )
    .unwrap();
    let settled = report
        .settled
        .iter()
        .map(|s| s.thread_id.clone().into())
        .collect::<Vec<_>>();
    host.start(&settled).await.unwrap();
    host
}

async fn eventually(label: &str, mut cond: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(30), async {
        while !cond() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for: {label}"));
}

fn start_thread_frame(
    req_id: &str,
    client_request_id: &str,
    title: &str,
    cwd: &Path,
    text: Option<&str>,
    parent: Option<ThreadId>,
) -> ClientFrame {
    ClientFrame::StartThread {
        additional_workspace_roots: None,
        interaction_mode: None,
        req_id: req_id.into(),
        client_request_id: client_request_id.into(),
        kind: if parent.is_some() {
            ThreadKind::Worker
        } else {
            ThreadKind::User
        },
        title: Some(title.into()),
        bot_id: None,
        parent,
        side_chat_of: None,
        model_selection: Some(test_model()),
        runtime_mode: None,
        cwd: Some(cwd.display().to_string()),
        text: text.map(str::to_owned),
        mode: None,
        workspace_strategy: None,
        project_id: None,
        attachments: None,
        context_records: None,
        machine: None,
    }
}

fn merge_back_key(client_request_id: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"goat2:merge-back:key:v1\0");
    hash.update(client_request_id.as_bytes());
    format!("{:x}", hash.finalize())
}

async fn caller_of(host: &Host, fake: &FakeEngine, id: &ThreadId) -> Caller {
    let token = fake
        .calls()
        .into_iter()
        .rev()
        .find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if &thread_id == id => Some(mcp_token),
            _ => None,
        })
        .expect("engine started");
    let grant = host.mcp().grant(&token).expect("token valid");
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(caller) = host.mcp().caller(&grant).await {
                return caller;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("caller active")
}

async fn spawn_delegated_child(host: &Host, parent: &Caller, task: &str) -> ThreadId {
    let input: ThreadStartMcpInput =
        serde_json::from_value(serde_json::json!({ "task": task })).unwrap();
    match host.mcp().thread_start(parent, input).await {
        SurfaceResult::Ok { value, .. } => {
            ThreadId::new(value["started"]["childThreadId"].as_str().unwrap())
        }
        other => panic!("expected child start ok, got {other:?}"),
    }
}

async fn live_caps_host() -> (tempfile::TempDir, Host, FakeEngine, ThreadId) {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let mut caps = goat2_host::engine::codex::codex_capabilities();
    caps.turns.supports_active_steering = true;
    fake.without_steering();
    fake.set_live_capabilities(Some(caps));
    let host = open_host(dir.path(), 1, fake.clone(), dir.path()).await;
    let id = host
        .command(start_thread_frame(
            "live-start",
            "live-start",
            "live",
            dir.path(),
            Some("start"),
            None,
        ))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("active", || fake.active_turn(&id).is_some()).await;
    (dir, host, fake, id)
}

#[tokio::test]
async fn live_caps_promotes_queued_input() {
    let (_dir, host, _fake, id) = live_caps_host().await;
    let input = host
        .command(ClientFrame::SendInput {
            machine: None,
            req_id: "q".into(),
            client_request_id: "q".into(),
            thread_id: id.clone(),
            text: "later".into(),
            mode: InputMode::Followup,
            attachments: None,
            context_records: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap()
        .input_id
        .unwrap();
    host.command(ClientFrame::PromoteToSteer {
        machine: None,
        req_id: "p".into(),
        client_request_id: "p".into(),
        thread_id: id,
        input_id: input,
    })
    .await
    .unwrap();
    host.shutdown().await;
}

#[tokio::test]
async fn live_caps_false_refuses_promotion() {
    check_unsteerable_agent_followup(true).await;
}

#[tokio::test]
async fn absent_live_caps_fall_back_to_static_no_steering() {
    check_unsteerable_agent_followup(false).await;
}

async fn check_unsteerable_agent_followup(live_override: bool) {
    let (_dir, host, fake, id) = live_caps_host().await;
    if live_override {
        let mut caps = goat2_host::engine::codex::codex_capabilities();
        caps.turns.supports_active_steering = true;
        fake.set_capabilities(caps.clone());
        caps.turns.supports_active_steering = false;
        fake.set_live_capabilities(Some(caps));
    } else {
        fake.set_live_capabilities(None);
    }
    let caller = caller_of(&host, &fake, &id).await;
    let child = spawn_delegated_child(&host, &caller, "child").await;
    eventually("child active", || fake.active_turn(&child).is_some()).await;
    let sent = host
        .mcp()
        .thread_send(
            &caller,
            goat2_host::api::ThreadSendArgs {
                thread_id: child.clone(),
                host: None,
                text: "additional".into(),
                mode: None,
                client_request_id: Some("negative-send".into()),
                wait_for_reply: None,
                wait_timeout_ms: None,
                reply_to: None,
                attachments: None,
                purpose: None,
                subject: None,
            },
        )
        .await;
    assert!(matches!(sent, SurfaceResult::Ok { .. }), "{sent:?}");
    eventually("agent send queued as followup", || {
        host.store().fold(&child).is_some_and(|fold| {
            fold.queued_inputs
                .iter()
                .any(|q| q.text == "additional" && q.mode == InputMode::Followup)
        })
    })
    .await;
    let input = host
        .command(ClientFrame::SendInput {
            machine: None,
            req_id: "negative-q".into(),
            client_request_id: "negative-q".into(),
            thread_id: id.clone(),
            text: "later".into(),
            mode: InputMode::Followup,
            attachments: None,
            context_records: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap()
        .input_id
        .unwrap();
    let error = host
        .command(ClientFrame::PromoteToSteer {
            machine: None,
            req_id: "negative-p".into(),
            client_request_id: "negative-p".into(),
            thread_id: id,
            input_id: input,
        })
        .await
        .unwrap_err();
    assert_eq!(error.reason, "steer_refused");
    host.shutdown().await;
}

#[tokio::test]
async fn live_caps_card_tracks_turn_readiness_and_stop() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    fake.without_steering();
    let mut caps = goat2_host::engine::codex::codex_capabilities();
    caps.turns.supports_active_steering = true;
    fake.set_live_capabilities(Some(caps));
    fake.hold_interrupts(true);
    let hold = fake.hold_all_turn_starts();
    let host = open_host(dir.path(), 1, fake.clone(), dir.path()).await;
    let id = host
        .command(start_thread_frame(
            "card-start",
            "card-start",
            "card",
            dir.path(),
            Some("start"),
            None,
        ))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("turn start held", || fake.turn_starts_held_by_all() == 1).await;
    let served = || host.serve_card(host.store().card(&id).unwrap());
    assert_ne!(served().can_promote_to_steer, Some(true));
    assert_eq!(host.store().card(&id).unwrap().can_promote_to_steer, None);
    hold.release();
    eventually("steer available", || {
        served().can_promote_to_steer == Some(true)
    })
    .await;
    host.command(ClientFrame::StopThread {
        machine: None,
        req_id: "card-stop".into(),
        client_request_id: "card-stop".into(),
        thread_id: id.clone(),
        expected_run_id: None,
    })
    .await
    .unwrap();
    eventually("stopping cannot steer", || {
        served().can_promote_to_steer == Some(false)
    })
    .await;
    fake.release_interrupts(&id);
    eventually("finished has no steer state", || {
        served().can_promote_to_steer.is_none()
    })
    .await;
    host.shutdown().await;
}

#[tokio::test]
async fn live_caps_empty_turn_id_refuses_promotion_as_starting() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        skip_turn_started: true,
        ..FakeScript::default()
    });
    fake.without_steering();
    let mut caps = goat2_host::engine::codex::codex_capabilities();
    caps.turns.supports_active_steering = true;
    fake.set_live_capabilities(Some(caps));
    fake.push_next_turn_result(goat2_engine_api::TurnStartResult::Accepted {
        turn_id: String::new(),
    });
    let host = open_host(dir.path(), 1, fake.clone(), dir.path()).await;
    let id = host
        .command(start_thread_frame(
            "empty-start",
            "empty-start",
            "empty",
            dir.path(),
            Some("start"),
            None,
        ))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("empty turn accepted", || fake.active_turn(&id).is_some()).await;
    let input = host
        .command(ClientFrame::SendInput {
            machine: None,
            req_id: "empty-q".into(),
            client_request_id: "empty-q".into(),
            thread_id: id.clone(),
            text: "later".into(),
            mode: InputMode::Followup,
            attachments: None,
            context_records: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap()
        .input_id
        .unwrap();
    let error = host
        .command(ClientFrame::PromoteToSteer {
            machine: None,
            req_id: "empty-promote".into(),
            client_request_id: "empty-promote".into(),
            thread_id: id,
            input_id: input,
        })
        .await
        .unwrap_err();
    assert_eq!(
        error.message,
        "the running turn is still starting; the message stays queued"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn live_caps_steers_child_wake() {
    let (_dir, host, fake, id) = live_caps_host().await;
    let caller = caller_of(&host, &fake, &id).await;
    let child = spawn_delegated_child(&host, &caller, "child").await;
    eventually("child active", || fake.active_turn(&child).is_some()).await;
    assert!(fake.finish_turn(&child, "done"));
    eventually("child wake should steer", || {
        host.store()
            .fold(&id)
            .is_some_and(|f| !f.steered_inputs.is_empty())
    })
    .await;
    host.shutdown().await;
}

#[tokio::test]
async fn live_caps_steers_mcp_send() {
    let (_dir, host, fake, id) = live_caps_host().await;
    let caller = caller_of(&host, &fake, &id).await;
    let child = spawn_delegated_child(&host, &caller, "child").await;
    eventually("child active", || fake.active_turn(&child).is_some()).await;
    let sent = host
        .mcp()
        .thread_send(
            &caller,
            goat2_host::api::ThreadSendArgs {
                thread_id: child.clone(),
                host: None,
                text: "additional".into(),
                mode: None,
                client_request_id: Some("live-send".into()),
                wait_for_reply: None,
                wait_timeout_ms: None,
                reply_to: None,
                attachments: None,
                purpose: None,
                subject: None,
            },
        )
        .await;
    assert!(matches!(sent, SurfaceResult::Ok { .. }), "{sent:?}");
    eventually("MCP send should steer", || {
        host.store()
            .fold(&child)
            .is_some_and(|f| !f.steered_inputs.is_empty())
    })
    .await;
    host.shutdown().await;
}

#[tokio::test]
async fn b3_durable_receipts_replay_and_conflict_across_host_restart() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().to_path_buf();
    let project_root = data_dir.join("proj-root");
    std::fs::create_dir(&project_root).unwrap();
    let work_dir = data_dir.join("work");
    std::fs::create_dir(&work_dir).unwrap();

    // Generation 1: execute CreateProject, ForkThread, and StopThread, then shut down cleanly.
    let (project_id, parent_id, fork_id) = {
        let fake = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        let host = open_host(&data_dir, 1, fake.clone(), &work_dir).await;

        let created = host
            .command(ClientFrame::CreateProject {
                req_id: "p1".into(),
                client_request_id: "b3-create-project".into(),
                title: ProjectText::parse("Alpha").unwrap(),
                workspace_root: Some(
                    ProjectText::parse(&project_root.display().to_string()).unwrap(),
                ),
                create_workspace_root_if_missing: Some(false),
                default_model_selection: None,
                scripts: None,
                machine: None,
            })
            .await
            .unwrap();
        let project_id = created.project_created.expect("created project").project.id;

        let parent_id = host
            .command(start_thread_frame(
                "s1",
                "b3-start-parent",
                "parent",
                &work_dir,
                Some("hello"),
                None,
            ))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        eventually("parent turn 1 active", || {
            fake.active_turn(&parent_id).is_some()
        })
        .await;
        assert!(fake.finish_turn(&parent_id, "done 1"));
        eventually("parent idle after turn 1", || {
            host.store()
                .fold(&parent_id)
                .unwrap()
                .active_run_id
                .is_none()
        })
        .await;

        let forked = host
            .command(ClientFrame::ForkThread {
                capabilities: None,
                req_id: "f1".into(),
                client_request_id: "b3-fork-thread".into(),
                thread_id: parent_id.clone(),
                parent: None,
                run_id: None,
                title: Some("Fork One".into()),
                worktree: None,
                machine: None,
            })
            .await
            .unwrap();
        let fork_id = forked.thread_id.expect("forked thread id");

        // Start a second run and stop it with a durable StopThread receipt.
        host.command(ClientFrame::SendInput {
            machine: None,
            req_id: "s2".into(),
            client_request_id: "b3-run2".into(),
            thread_id: parent_id.clone(),
            text: "second turn".into(),
            mode: InputMode::Followup,
            attachments: None,
            context_records: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
        eventually("parent turn 2 active", || {
            fake.active_turn(&parent_id).is_some()
        })
        .await;
        host.command(ClientFrame::StopThread {
            machine: None,
            req_id: "st1".into(),
            client_request_id: "b3-stop-thread".into(),
            thread_id: parent_id.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
        eventually("parent idle after stop", || {
            host.store()
                .fold(&parent_id)
                .unwrap()
                .active_run_id
                .is_none()
        })
        .await;

        host.shutdown().await;
        (project_id, parent_id, fork_id)
    };

    // Generation 2: reopen host on the same data_dir and verify replay + conflict semantics.
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = open_host(&data_dir, 2, fake.clone(), &work_dir).await;
    let cards_before = host.store().cards().len();

    // 1. CreateProject replay returns same project without creating a second one.
    let replayed_proj = host
        .command(ClientFrame::CreateProject {
            req_id: "p2".into(),
            client_request_id: "b3-create-project".into(),
            title: ProjectText::parse("Alpha").unwrap(),
            workspace_root: Some(ProjectText::parse(&project_root.display().to_string()).unwrap()),
            create_workspace_root_if_missing: Some(false),
            default_model_selection: None,
            scripts: None,
            machine: None,
        })
        .await
        .unwrap();
    assert_eq!(
        replayed_proj.project_created.unwrap().project.id,
        project_id
    );

    // CreateProject conflict with different title.
    let proj_conflict = host
        .command(ClientFrame::CreateProject {
            req_id: "p3".into(),
            client_request_id: "b3-create-project".into(),
            title: ProjectText::parse("Beta").unwrap(),
            workspace_root: Some(ProjectText::parse(&project_root.display().to_string()).unwrap()),
            create_workspace_root_if_missing: Some(false),
            default_model_selection: None,
            scripts: None,
            machine: None,
        })
        .await
        .unwrap_err();
    assert_eq!(proj_conflict.reason, "idempotency_conflict");

    // 2. ForkThread replay returns same thread_id without creating another fork.
    let replayed_fork = host
        .command(ClientFrame::ForkThread {
            capabilities: None,
            req_id: "f2".into(),
            client_request_id: "b3-fork-thread".into(),
            thread_id: parent_id.clone(),
            parent: None,
            run_id: None,
            title: Some("Fork One".into()),
            worktree: None,
            machine: None,
        })
        .await
        .unwrap();
    assert_eq!(replayed_fork.thread_id, Some(fork_id));
    assert_eq!(host.store().cards().len(), cards_before);

    // ForkThread conflict with different title.
    let fork_conflict = host
        .command(ClientFrame::ForkThread {
            capabilities: None,
            req_id: "f3".into(),
            client_request_id: "b3-fork-thread".into(),
            thread_id: parent_id.clone(),
            parent: None,
            run_id: None,
            title: Some("Fork Different".into()),
            worktree: None,
            machine: None,
        })
        .await
        .unwrap_err();
    assert_eq!(fork_conflict.reason, "idempotency_conflict");

    // 3. Start a fresh run on parent, then replay old StopThread receipt: it MUST replay without
    // interrupting the newly active run.
    host.command(ClientFrame::SendInput {
        machine: None,
        req_id: "s3".into(),
        client_request_id: "b3-run3".into(),
        thread_id: parent_id.clone(),
        text: "third turn".into(),
        mode: InputMode::Followup,
        attachments: None,
        context_records: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    eventually("parent turn 3 active", || {
        fake.active_turn(&parent_id).is_some()
    })
    .await;
    let interrupts_before = fake
        .calls()
        .iter()
        .filter(|c| matches!(c, FakeCall::Interrupt { .. }))
        .count();
    host.command(ClientFrame::StopThread {
        machine: None,
        req_id: "st2".into(),
        client_request_id: "b3-stop-thread".into(),
        thread_id: parent_id.clone(),
        expected_run_id: None,
    })
    .await
    .unwrap();
    let interrupts_after = fake
        .calls()
        .iter()
        .filter(|c| matches!(c, FakeCall::Interrupt { .. }))
        .count();
    assert_eq!(
        interrupts_after, interrupts_before,
        "replayed StopThread across restart must not interrupt a new run"
    );
    assert!(fake.active_turn(&parent_id).is_some());

    assert!(fake.finish_turn(&parent_id, "done 3"));
    host.shutdown().await;
    drop(host);

    // Verify only 1 project exists on disk.
    let projects = Projects::open(ProjectsOptions::for_data_dir(&data_dir)).unwrap();
    assert_eq!(projects.list(false).len(), 1);
}

#[tokio::test]
async fn b6_merge_back_receipt_recovers_after_crash_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().to_path_buf();
    let work_dir = data_dir.join("work");
    std::fs::create_dir(&work_dir).unwrap();

    // Generation 1: create origin + fork, complete a run on fork, run one MergeBack,
    // then rewrite SQLite receipts to simulate crashes before accept (one present in log, one absent).
    let (origin_id, fork_id, accepted_input_id) = {
        let fake = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        let host = open_host(&data_dir, 1, fake.clone(), &work_dir).await;

        let origin_id = host
            .command(start_thread_frame(
                "o1",
                "b6-origin",
                "origin",
                &work_dir,
                Some("origin run"),
                None,
            ))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        eventually("origin turn 1 active", || {
            fake.active_turn(&origin_id).is_some()
        })
        .await;
        assert!(fake.finish_turn(&origin_id, "origin done"));
        eventually("origin idle", || {
            host.store()
                .fold(&origin_id)
                .unwrap()
                .active_run_id
                .is_none()
        })
        .await;

        let fork_id = host
            .command(ClientFrame::ForkThread {
                capabilities: None,
                req_id: "f1".into(),
                client_request_id: "b6-fork".into(),
                thread_id: origin_id.clone(),
                parent: None,
                run_id: None,
                title: Some("fork".into()),
                worktree: None,
                machine: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();

        host.command(ClientFrame::SendInput {
            machine: None,
            req_id: "fs1".into(),
            client_request_id: "b6-fork-run".into(),
            thread_id: fork_id.clone(),
            text: "fork work".into(),
            mode: InputMode::Followup,
            attachments: None,
            context_records: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
        eventually("fork turn 1 active", || {
            fake.active_turn(&fork_id).is_some()
        })
        .await;
        assert!(fake.finish_turn(&fork_id, "fork answer"));
        eventually("fork idle", || {
            host.store().fold(&fork_id).unwrap().active_run_id.is_none()
        })
        .await;

        let merged = host
            .command(ClientFrame::MergeBack {
                machine: None,
                req_id: "m1".into(),
                client_request_id: "b6-merge-present".into(),
                thread_id: fork_id.clone(),
                target_thread_id: origin_id.clone(),
                run_id: None,
            })
            .await
            .unwrap();
        let accepted_input_id = merged.input_id.expect("merge-back input id");
        eventually("origin merge turn active", || {
            fake.active_turn(&origin_id).is_some()
        })
        .await;
        assert!(fake.finish_turn(&origin_id, "merged 1"));
        eventually("origin idle after merge 1", || {
            host.store()
                .fold(&origin_id)
                .unwrap()
                .active_run_id
                .is_none()
        })
        .await;

        let origin_epoch = host.store().card(&origin_id).unwrap().epoch.to_string();
        host.shutdown().await;

        // Mutate mcp-keys.sqlite directly to simulate two crashed prior-boot Admitting receipts:
        // 1) "b6-merge-present": target log HAS the MergeBack input -> must reconcile to Accepted.
        // 2) "b6-merge-absent": target log has NO MergeBack input -> must release so retry succeeds.
        let db_path = data_dir.join("mcp-keys").join("mcp-keys.sqlite");
        let db = Connection::open(&db_path).unwrap();
        let present_key = merge_back_key("b6-merge-present");
        let (digest, row_json): (String, String) = db
            .query_row(
                "SELECT digest, row FROM merge_back_receipts WHERE key = ?1",
                [&present_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let mut row: serde_json::Value = serde_json::from_str(&row_json).unwrap();
        row["state"] = serde_json::json!({
            "state": "admitting",
            "boundary": {
                "epoch": origin_epoch,
                "lower_seq": 1,
                "incarnation": origin_epoch,
            }
        });
        db.execute(
            "UPDATE merge_back_receipts SET state = 'admitting', expires_at = NULL, row = ?1 WHERE key = ?2",
            params![serde_json::to_string(&row).unwrap(), present_key],
        )
        .unwrap();

        let absent_key = merge_back_key("b6-merge-absent");
        let absent_row = serde_json::json!({
            "key": absent_key,
            "digest": digest,
            "boot": row["boot"],
            "attempt": "prior-crash-attempt",
            "state": {
                "state": "admitting",
                "boundary": {
                    "epoch": origin_epoch,
                    "lower_seq": 1,
                    "incarnation": origin_epoch,
                }
            }
        });
        db.execute(
            "INSERT INTO merge_back_receipts (key, digest, state, expires_at, row) VALUES (?1, ?2, 'admitting', NULL, ?3)",
            params![absent_key, digest, serde_json::to_string(&absent_row).unwrap()],
        )
        .unwrap();

        (origin_id, fork_id, accepted_input_id)
    };

    // Generation 2: startup and retry reconciliation must recover both crashed receipts.
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = open_host(&data_dir, 2, fake.clone(), &work_dir).await;

    // 1. Present-in-log receipt reconciles to Accepted replay without appending a duplicate input.
    let replayed = host
        .command(ClientFrame::MergeBack {
            machine: None,
            req_id: "m2".into(),
            client_request_id: "b6-merge-present".into(),
            thread_id: fork_id.clone(),
            target_thread_id: origin_id.clone(),
            run_id: None,
        })
        .await
        .unwrap();
    assert_eq!(replayed.input_id, Some(accepted_input_id.clone()));

    // 2. Absent-from-log receipt is released (not wedged in Unknown) so retry admits cleanly.
    let recovered = host
        .command(ClientFrame::MergeBack {
            machine: None,
            req_id: "m3".into(),
            client_request_id: "b6-merge-absent".into(),
            thread_id: fork_id.clone(),
            target_thread_id: origin_id.clone(),
            run_id: None,
        })
        .await
        .unwrap();
    let second_input_id = recovered.input_id.expect("recovered merge-back input id");
    assert_ne!(second_input_id, accepted_input_id);

    eventually("origin recovered merge turn active", || {
        fake.active_turn(&origin_id).is_some()
    })
    .await;
    assert!(fake.finish_turn(&origin_id, "merged 2"));

    let merge_events = host
        .store()
        .read_after(&origin_id, 0)
        .unwrap()
        .into_iter()
        .filter(|line| {
            matches!(
                &line.event,
                LogEvent::InputAccepted(input) if input.kind == Some(InputKind::MergeBack)
            )
        })
        .count();
    assert_eq!(
        merge_events, 2,
        "one original merge-back plus one recovered retry"
    );

    host.shutdown().await;
}

#[tokio::test]
async fn b5_child_wakes_coalesce_ahead_of_human_and_mutation_guards_hold() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().to_path_buf();
    let work_dir = data_dir.join("work");
    std::fs::create_dir(&work_dir).unwrap();

    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = open_host(&data_dir, 1, fake.clone(), &work_dir).await;

    let parent_id = host
        .command(start_thread_frame(
            "p1",
            "b5-parent",
            "parent",
            &work_dir,
            Some("parent turn 1"),
            None,
        ))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("parent turn 1 active", || {
        fake.active_turn(&parent_id).is_some()
    })
    .await;

    // Set parent thread follow-up mode to Followup so delegated child completions queue while
    // turn 1 is active (explicit human steer still enters the active turn immediately).
    let set_followup: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "change_thread",
        "reqId": "fm1",
        "clientRequestId": "b5-followup-mode",
        "threadId": parent_id,
        "followUpMode": "followup"
    }))
    .unwrap();
    host.command(set_followup).await.unwrap();

    // Queue two human messages BEFORE any child-completion wakes arrive. The first waits as a
    // collect message so it never joins the second's run (a person's adjacent plain follow-ups
    // share one) and stays queued for the reorder guards below.
    let human_1 = host
        .command(ClientFrame::SendInput {
            machine: None,
            req_id: "h1".into(),
            client_request_id: "b5-human-1".into(),
            thread_id: parent_id.clone(),
            text: "human first".into(),
            mode: InputMode::Collect,
            attachments: None,
            context_records: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap()
        .input_id
        .unwrap();
    let human_2 = host
        .command(ClientFrame::SendInput {
            machine: None,
            req_id: "h2".into(),
            client_request_id: "b5-human-2".into(),
            thread_id: parent_id.clone(),
            text: "human second".into(),
            mode: InputMode::Followup,
            attachments: None,
            context_records: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap()
        .input_id
        .unwrap();

    // Launch two delegated child threads and complete both while parent turn 1 is still active.
    let parent_caller = caller_of(&host, &fake, &parent_id).await;
    let child_1 = spawn_delegated_child(&host, &parent_caller, "do child 1").await;
    let child_2 = spawn_delegated_child(&host, &parent_caller, "do child 2").await;
    eventually("both children active", || {
        fake.active_turn(&child_1).is_some() && fake.active_turn(&child_2).is_some()
    })
    .await;
    assert!(fake.finish_turn(&child_1, "child one done"));
    assert!(fake.finish_turn(&child_2, "child two done"));

    // Child wakes always steer into a steerable active turn; cancel those steers on the fake
    // engine so they fall back to the tail of `queued_inputs` as Followup ([h1, h2, c1, c2]) and
    // we can exercise queued child-wake coalescing, mutation guards, and concurrent human steer.
    eventually("both child wakes steered into parent", || {
        host.store()
            .fold(&parent_id)
            .is_some_and(|f| f.steered_inputs.len() == 2)
    })
    .await;
    let turn_1 = fake.active_turn(&parent_id).unwrap();
    let steered_wakes: Vec<_> = host
        .store()
        .fold(&parent_id)
        .unwrap()
        .steered_inputs
        .into_iter()
        .map(|q| q.input_id)
        .collect();
    for wake_id in steered_wakes {
        fake.emit(
            &parent_id,
            goat2_host::engine::EngineEvent::SteerUpdated {
                turn_id: turn_1.clone(),
                input_ids: vec![wake_id],
                status: goat2_host::engine::SteerStatus::Cancelled {
                    reason: "turn busy; deferring child wake".into(),
                },
            },
        );
    }

    eventually("parent has 2 human + 2 child queued inputs", || {
        let q = &host.store().fold(&parent_id).unwrap().queued_inputs;
        let child_count = q
            .iter()
            .filter(|i| matches!(i.source, InputSource::Child { .. }))
            .count();
        child_count == 2 && q.len() >= 4
    })
    .await;

    let child_wakes: Vec<_> = host
        .store()
        .fold(&parent_id)
        .unwrap()
        .queued_inputs
        .into_iter()
        .filter(|i| matches!(i.source, InputSource::Child { .. }))
        .map(|i| i.input_id)
        .collect();
    assert_eq!(child_wakes.len(), 2);
    let wake_1 = child_wakes[0].clone();
    let wake_2 = child_wakes[1].clone();

    // Mutation guards:
    // 1) Blank/whitespace edit rejected.
    assert_eq!(
        host.command(ClientFrame::EditQueued {
            machine: None,
            req_id: "g1".into(),
            client_request_id: "b5-blank-edit".into(),
            thread_id: parent_id.clone(),
            input_id: human_1.clone(),
            text: "  \t\n ".into(),
            expected_queue_revision: None,
        })
        .await
        .unwrap_err()
        .reason,
        "invalid_request"
    );
    // 2) Child wake cannot be edited, cancelled, or promoted.
    assert_eq!(
        host.command(ClientFrame::EditQueued {
            machine: None,
            req_id: "g2".into(),
            client_request_id: "b5-edit-child".into(),
            thread_id: parent_id.clone(),
            input_id: wake_1.clone(),
            text: "tampered".into(),
            expected_queue_revision: None,
        })
        .await
        .unwrap_err()
        .reason,
        "not_allowed"
    );
    assert_eq!(
        host.command(ClientFrame::CancelQueued {
            machine: None,
            req_id: "g3".into(),
            client_request_id: "b5-cancel-child".into(),
            thread_id: parent_id.clone(),
            input_id: wake_1.clone(),
            expected_queue_revision: None,
        })
        .await
        .unwrap_err()
        .reason,
        "not_allowed"
    );
    assert_eq!(
        host.command(ClientFrame::PromoteToSteer {
            machine: None,
            req_id: "g4".into(),
            client_request_id: "b5-promote-child".into(),
            thread_id: parent_id.clone(),
            input_id: wake_1.clone(),
        })
        .await
        .unwrap_err()
        .reason,
        "steer_refused"
    );
    // 3) Reorder cannot move or swap child wakes in either direction (including [h,c]->[c,h] and
    // partial reorders that implicitly shift a child wake), while legitimate human-only reorders
    // [h1, h2, c1, c2] -> [h2, h1, c1, c2] succeed.
    assert_eq!(
        host.command(ClientFrame::ReorderQueued {
            machine: None,
            req_id: "g5".into(),
            client_request_id: "b5-reorder-swap-children".into(),
            thread_id: parent_id.clone(),
            input_ids: vec![
                wake_2.clone(),
                wake_1.clone(),
                human_1.clone(),
                human_2.clone(),
            ],
            expected_queue_revision: None,
        })
        .await
        .unwrap_err()
        .reason,
        "not_allowed"
    );
    // Moving child wakes earlier ([h1, h2, c1, c2] -> [c1, c2, h1, h2]) is refused.
    assert_eq!(
        host.command(ClientFrame::ReorderQueued {
            machine: None,
            req_id: "g5b".into(),
            client_request_id: "b5-reorder-child-earlier".into(),
            thread_id: parent_id.clone(),
            input_ids: vec![
                wake_1.clone(),
                wake_2.clone(),
                human_1.clone(),
                human_2.clone(),
            ],
            expected_queue_revision: None,
        })
        .await
        .unwrap_err()
        .reason,
        "not_allowed"
    );
    // Partial reorder that implicitly moves wake_1 ahead of human_1 is refused.
    assert_eq!(
        host.command(ClientFrame::ReorderQueued {
            machine: None,
            req_id: "g5c".into(),
            client_request_id: "b5-reorder-partial-moves-child".into(),
            thread_id: parent_id.clone(),
            input_ids: vec![wake_1.clone()],
            expected_queue_revision: None,
        })
        .await
        .unwrap_err()
        .reason,
        "not_allowed"
    );
    // Queue currently has [human_1, human_2, wake_1, wake_2]; swapping human_2 and human_1 works
    // without moving wake_1 or wake_2.
    host.command(ClientFrame::ReorderQueued {
        machine: None,
        req_id: "g6".into(),
        client_request_id: "b5-reorder-humans-before-child-ok".into(),
        thread_id: parent_id.clone(),
        input_ids: vec![
            human_2.clone(),
            human_1.clone(),
            wake_1.clone(),
            wake_2.clone(),
        ],
        expected_queue_revision: None,
    })
    .await
    .unwrap();

    // Human steer still enters active run immediately even while child wakes are queued.
    let steer_id = host
        .command(ClientFrame::SendInput {
            machine: None,
            req_id: "st1".into(),
            client_request_id: "b5-human-steer".into(),
            thread_id: parent_id.clone(),
            text: "urgent steer".into(),
            mode: InputMode::Steer,
            attachments: None,
            context_records: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap()
        .input_id
        .unwrap();
    assert!(fake.calls().iter().any(|call| {
        matches!(call, FakeCall::Steer { thread_id, input_ids, .. } if thread_id == &parent_id && input_ids == &vec![steer_id.to_string()])
    }));
    let turn_id = fake.active_turn(&parent_id).unwrap();
    fake.emit(
        &parent_id,
        goat2_host::engine::EngineEvent::SteerUpdated {
            turn_id,
            input_ids: vec![steer_id.clone()],
            status: goat2_host::engine::SteerStatus::Completed,
        },
    );

    // Finish turn 1 -> turn 2 MUST coalesce BOTH child wakes into 1 wake run ahead of human_2.
    assert!(fake.finish_turn(&parent_id, "parent turn 1 done"));
    eventually("parent turn 2 started with coalesced child wakes", || {
        fake.turn_attempts()
            .into_iter()
            .filter(|(t, _)| t == &parent_id)
            .count()
            == 2
    })
    .await;
    let parent_turns: Vec<_> = fake
        .turn_attempts()
        .into_iter()
        .filter(|(t, _)| t == &parent_id)
        .map(|(_, ids)| ids)
        .collect();
    assert_eq!(
        parent_turns[1].len(),
        2,
        "all pending child wakes coalesce into one wake run ahead of human follow-ups"
    );
    assert!(parent_turns[1].iter().any(|s| s.contains("child one done")));
    assert!(parent_turns[1].iter().any(|s| s.contains("child two done")));

    // Finish turn 2 -> turn 3 MUST run human_2 (human messages waited at most 1 wake run).
    assert!(fake.finish_turn(&parent_id, "parent turn 2 done"));
    eventually("parent turn 3 started with human_2", || {
        fake.turn_attempts()
            .into_iter()
            .filter(|(t, _)| t == &parent_id)
            .count()
            == 3
    })
    .await;
    let parent_turns: Vec<_> = fake
        .turn_attempts()
        .into_iter()
        .filter(|(t, _)| t == &parent_id)
        .map(|(_, ids)| ids)
        .collect();
    assert_eq!(parent_turns[2], vec!["human second".to_string()]);

    // Verify Stop holds both child wakes and human messages.
    let parent_caller_3 = caller_of(&host, &fake, &parent_id).await;
    let child_3 = spawn_delegated_child(&host, &parent_caller_3, "do child 3").await;
    eventually("child 3 active", || fake.active_turn(&child_3).is_some()).await;
    assert!(fake.finish_turn(&child_3, "child three done"));
    eventually("child 3 wake steered into parent", || {
        host.store().fold(&parent_id).is_some_and(|f| {
            f.steered_inputs.iter().any(
                |q| matches!(&q.source, InputSource::Child { thread_id } if thread_id == &child_3),
            )
        })
    })
    .await;
    let turn_3 = fake.active_turn(&parent_id).unwrap();
    let steered_wake_3 = host
        .store()
        .fold(&parent_id)
        .unwrap()
        .steered_inputs
        .into_iter()
        .find(|q| matches!(&q.source, InputSource::Child { thread_id } if thread_id == &child_3))
        .unwrap()
        .input_id;
    fake.emit(
        &parent_id,
        goat2_host::engine::EngineEvent::SteerUpdated {
            turn_id: turn_3,
            input_ids: vec![steered_wake_3],
            status: goat2_host::engine::SteerStatus::Cancelled {
                reason: "turn busy; deferring child 3 wake".into(),
            },
        },
    );
    eventually("child 3 wake queued on parent", || {
        host.store()
            .fold(&parent_id)
            .unwrap()
            .queued_inputs
            .iter()
            .any(|q| matches!(&q.source, InputSource::Child { thread_id } if thread_id == &child_3))
    })
    .await;
    // Queue now has [human_1, wake_3]; add human_3 after wake_3 so [human_1, wake_3, human_3]
    // lets us verify the converse ([c, h] -> [h, c]) and cross-child human swap are refused.
    let wake_3 = host
        .store()
        .fold(&parent_id)
        .unwrap()
        .queued_inputs
        .into_iter()
        .find(|q| matches!(&q.source, InputSource::Child { thread_id } if thread_id == &child_3))
        .unwrap()
        .input_id;
    let human_3 = host
        .command(ClientFrame::SendInput {
            machine: None,
            req_id: "h3".into(),
            client_request_id: "b5-human-3".into(),
            thread_id: parent_id.clone(),
            text: "human third".into(),
            mode: InputMode::Followup,
            attachments: None,
            context_records: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap()
        .input_id
        .unwrap();
    // Moving human_3 ahead of wake_3 ([..., wake_3, human_3] -> [..., human_3, wake_3]) is refused.
    assert_eq!(
        host.command(ClientFrame::ReorderQueued {
            machine: None,
            req_id: "g9".into(),
            client_request_id: "b5-reorder-human-ahead-of-child".into(),
            thread_id: parent_id.clone(),
            input_ids: vec![human_1.clone(), human_3.clone(), wake_3.clone()],
            expected_queue_revision: None,
        })
        .await
        .unwrap_err()
        .reason,
        "not_allowed"
    );
    // Swapping human_1 and human_3 across wake_3 (leaving wake_3 at index 1) is also refused.
    assert_eq!(
        host.command(ClientFrame::ReorderQueued {
            machine: None,
            req_id: "g10".into(),
            client_request_id: "b5-reorder-humans-across-child".into(),
            thread_id: parent_id.clone(),
            input_ids: vec![human_3.clone(), wake_3.clone(), human_1.clone()],
            expected_queue_revision: None,
        })
        .await
        .unwrap_err()
        .reason,
        "not_allowed"
    );

    host.command(ClientFrame::StopThread {
        machine: None,
        req_id: "stop-hold".into(),
        client_request_id: "b5-stop-holds-both".into(),
        thread_id: parent_id.clone(),
        expected_run_id: None,
    })
    .await
    .unwrap();
    eventually("parent idle and held after stop", || {
        host.store()
            .fold(&parent_id)
            .unwrap()
            .active_run_id
            .is_none()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(120)).await;
    let parent_turn_count = fake
        .turn_attempts()
        .into_iter()
        .filter(|(t, _)| t == &parent_id)
        .count();
    assert_eq!(
        parent_turn_count, 3,
        "Stop must hold both queued child wakes and queued human messages"
    );

    host.shutdown().await;
}

#[tokio::test]
async fn c2_promote_to_steer_fails_closed_after_stop_and_non_steerable_with_zero_input_changed() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().to_path_buf();
    let work_dir = data_dir.join("work");
    std::fs::create_dir(&work_dir).unwrap();

    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    fake.hold_interrupts(true);
    let host = open_host(&data_dir, 1, fake.clone(), &work_dir).await;

    let id = host
        .command(start_thread_frame(
            "r1",
            "c2-start",
            "queue guard",
            &work_dir,
            Some("start"),
            None,
        ))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("turn 1 active", || fake.active_turn(&id).is_some()).await;

    let input = host
        .command(ClientFrame::SendInput {
            machine: None,
            req_id: "r2".into(),
            client_request_id: "c2-send".into(),
            thread_id: id.clone(),
            text: "later".into(),
            mode: InputMode::Followup,
            attachments: None,
            context_records: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap()
        .input_id
        .unwrap();

    // Stop the active turn (engine holds interrupt so run.stopping == true).
    host.command(ClientFrame::StopThread {
        machine: None,
        req_id: "r4".into(),
        client_request_id: "c2-stop".into(),
        thread_id: id.clone(),
        expected_run_id: None,
    })
    .await
    .unwrap();

    let error = host
        .command(ClientFrame::PromoteToSteer {
            machine: None,
            req_id: "r5".into(),
            client_request_id: "c2-promote-stopping".into(),
            thread_id: id.clone(),
            input_id: input.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(error.reason, "steer_refused");

    let fold = host.store().fold(&id).unwrap();
    assert!(
        fold.queued_inputs
            .iter()
            .any(|q| q.input_id == input && q.text == "later" && q.mode == InputMode::Followup),
        "refused promote must leave queued input untouched"
    );
    let changed = host
        .store()
        .read_after(&id, 0)
        .unwrap()
        .into_iter()
        .filter(|line| {
            matches!(
                &line.event,
                LogEvent::InputChanged(change) if change.input_id == input
            )
        })
        .count();
    assert_eq!(
        changed, 0,
        "refused promote must write zero InputChanged events"
    );

    // Release interrupt so thread becomes idle, then verify promote while idle also fails closed
    // with zero InputChanged events.
    fake.release_interrupts(&id);
    eventually("thread idle after interrupt release", || {
        host.store().fold(&id).unwrap().active_run_id.is_none()
    })
    .await;
    let idle_err = host
        .command(ClientFrame::PromoteToSteer {
            machine: None,
            req_id: "r6".into(),
            client_request_id: "c2-promote-idle".into(),
            thread_id: id.clone(),
            input_id: input.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(idle_err.reason, "steer_refused");
    let changed_after_idle = host
        .store()
        .read_after(&id, 0)
        .unwrap()
        .into_iter()
        .filter(|line| {
            matches!(
                &line.event,
                LogEvent::InputChanged(change) if change.input_id == input
            )
        })
        .count();
    assert_eq!(changed_after_idle, 0);

    // Also verify non-steerable engine refuses promote with zero InputChanged written.
    fake.without_steering();
    let id2 = host
        .command(start_thread_frame(
            "r7",
            "c2-start-nosteer",
            "no steer",
            &work_dir,
            Some("start 2"),
            None,
        ))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("thread 2 turn active", || fake.active_turn(&id2).is_some()).await;
    let input2 = host
        .command(ClientFrame::SendInput {
            machine: None,
            req_id: "r8".into(),
            client_request_id: "c2-send-nosteer".into(),
            thread_id: id2.clone(),
            text: "queued on non-steerable".into(),
            mode: InputMode::Followup,
            attachments: None,
            context_records: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap()
        .input_id
        .unwrap();
    let nosteer_err = host
        .command(ClientFrame::PromoteToSteer {
            machine: None,
            req_id: "r9".into(),
            client_request_id: "c2-promote-nosteer".into(),
            thread_id: id2.clone(),
            input_id: input2.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(nosteer_err.reason, "steer_refused");
    let changed2 = host
        .store()
        .read_after(&id2, 0)
        .unwrap()
        .into_iter()
        .filter(|line| {
            matches!(
                &line.event,
                LogEvent::InputChanged(change) if change.input_id == input2
            )
        })
        .count();
    assert_eq!(changed2, 0);

    assert!(fake.finish_turn(&id2, "done"));
    host.shutdown().await;
}
