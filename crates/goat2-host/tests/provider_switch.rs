//! G16 H1 + H2 (v1 ProviderSwitchService / ProviderSessionTransitionPolicy / ContextHandoffDelivery
//! @ 7514fe58d14): a started thread moves to another provider instance through a context handoff
//! when both drivers support it (`supportsProviderSwitchingViaHandoff`). The move is written while
//! the thread is idle; the first run on the new instance delivers the redacted thread history,
//! publishes a live `pending` handoff item, and commits a `ready` (or `failed`) `handoff` item
//! clearing `pendingHandoff`.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    ClientFrame, CoveredRunOrdinals, EngineDriver, HandoffStatus, InputMode, LogEvent,
    ModelSelection, RequestOutcome, ThreadId, ThreadKind, TurnItem, TurnItemBody, TurnItemStatus,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::TurnStartResult;
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};
use tokio_tungstenite::tungstenite::Message;

async fn setup(script: FakeScript) -> (Host, FakeEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(script);
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    add_instance(&host, "codex-2", true).await;
    (host, fake, dir)
}

async fn add_instance(host: &Host, id: &str, enabled: bool) {
    host.command(ClientFrame::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: format!("instance-{id}-{enabled}"),
        instance_id: id.into(),
        driver: "codex".into(),
        acp_agent_id: None,
        enabled,
        display_name: Some("Account 2".into()),
        config: Default::default(),
        environment: Vec::new(),
        create_only: false,
        machine: None,
    })
    .await
    .unwrap();
}

fn selection(instance: &str) -> ModelSelection {
    ModelSelection {
        instance_id: instance.into(),
        model: "gpt-6.1-terra".into(),
        options: None,
    }
}

fn change(id: &ThreadId, key: &str, instance: &str) -> ClientFrame {
    ClientFrame::ChangeThread {
        machine: None,
        interaction_mode: None,
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id: id.clone(),
        model_selection: Some(selection(instance)),
        runtime_mode: None,
        follow_up_mode: None,
    }
}

fn send(id: &ThreadId, key: &str) -> ClientFrame {
    ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id: id.clone(),
        text: "go".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    }
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn started_thread(host: &Host) -> ThreadId {
    host.command(ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        project_id: None,
        req_id: "r".into(),
        client_request_id: "start".into(),
        kind: ThreadKind::User,
        title: Some("g16".into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(selection("codex")),
        runtime_mode: None,
        cwd: Some("/tmp".into()),
        text: Some("hello".into()),
        mode: None,
        workspace_strategy: None,
    })
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

fn switches(host: &Host, id: &ThreadId) -> Vec<goat2_contracts::ProviderSwitched> {
    host.store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::ProviderSwitched(s) => Some(*s),
            _ => None,
        })
        .collect()
}

fn idle(host: &Host, id: &ThreadId) -> bool {
    host.store()
        .fold(id)
        .is_some_and(|f| f.active_run_id.is_none() && f.counters.runs > 0)
}

#[tokio::test]
async fn usage_limit_retry_after_provider_switch_replays_failed_run() {
    use goat2_host::engine::{EngineEvent, TurnOutcome};
    let (host, fake, _dir) = setup(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    })
    .await;
    let id = started_thread(&host).await;
    eventually("active run", || fake.active_turn(&id).is_some()).await;
    let turn = fake.active_turn(&id).unwrap();
    let run_id = host.store().fold(&id).unwrap().active_run_id.unwrap();
    assert!(fake.emit(
        &id,
        EngineEvent::UsageLimited {
            turn_id: Some(turn.clone()),
            message: "limit".into(),
            reset_at: None
        }
    ));
    assert!(fake.emit(
        &id,
        EngineEvent::TurnFinished {
            turn_id: turn,
            outcome: TurnOutcome::Failed {
                reason: "limit".into()
            }
        }
    ));
    eventually("failed with limit", || {
        idle(&host, &id)
            && host
                .store()
                .fold(&id)
                .unwrap()
                .open_requests
                .iter()
                .any(|r| r.kind == goat2_contracts::RequestKind::UsageLimit)
    })
    .await;
    host.command(change(&id, "usage-limit-switch", "codex-2"))
        .await
        .unwrap();
    host.command(ClientFrame::RetryThread {
        machine: None,
        req_id: "r-retry-switch".into(),
        client_request_id: "retry-switch".into(),
        thread_id: id.clone(),
        skip_setup: None,
        expected_run_id: Some(run_id),
    })
    .await
    .unwrap();
    eventually("retry on switched provider", || {
        host.store().fold(&id).unwrap().counters.runs == 2 && fake.active_turn(&id).is_some()
    })
    .await;
    assert_eq!(
        host.store()
            .card(&id)
            .unwrap()
            .engine
            .provider_instance_id
            .as_str(),
        "codex-2"
    );
}

#[tokio::test]
async fn usage_limit_retry_after_model_change_uses_new_model() {
    use goat2_host::engine::{EngineEvent, TurnOutcome};
    let (host, fake, _dir) = setup(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    })
    .await;
    let id = started_thread(&host).await;
    eventually("active run", || fake.active_turn(&id).is_some()).await;
    let turn = fake.active_turn(&id).unwrap();
    assert!(fake.emit(
        &id,
        EngineEvent::UsageLimited {
            turn_id: Some(turn.clone()),
            message: "limit".into(),
            reset_at: None
        }
    ));
    assert!(fake.emit(
        &id,
        EngineEvent::TurnFinished {
            turn_id: turn,
            outcome: TurnOutcome::Failed {
                reason: "limit".into()
            }
        }
    ));
    eventually("failed with limit", || {
        idle(&host, &id)
            && host
                .store()
                .fold(&id)
                .unwrap()
                .open_requests
                .iter()
                .any(|r| r.kind == goat2_contracts::RequestKind::UsageLimit)
    })
    .await;
    let mut frame = change(&id, "usage-limit-model", "codex");
    if let ClientFrame::ChangeThread {
        model_selection: Some(selection),
        ..
    } = &mut frame
    {
        selection.model = "new-model".into();
    }
    host.command(frame).await.unwrap();
    let run_id = host
        .store()
        .read_after(&id, 0)
        .unwrap()
        .into_iter()
        .find_map(|line| match line.event {
            LogEvent::RunStarted(run) => Some(run.run_id),
            _ => None,
        })
        .unwrap();
    host.command(ClientFrame::RetryThread {
        machine: None,
        req_id: "r-retry-model".into(),
        client_request_id: "retry-model".into(),
        thread_id: id.clone(),
        skip_setup: None,
        expected_run_id: Some(run_id),
    })
    .await
    .unwrap();
    eventually("retry on new model", || {
        fake.calls()
            .iter()
            .filter(|call| matches!(call, FakeCall::Turn { thread_id, .. } if thread_id == &id))
            .count()
            == 2
    })
    .await;
    assert!(fake.calls().iter().any(|call| matches!(call, FakeCall::Turn { thread_id, model, .. } if thread_id == &id && model == "new-model")));
}

#[tokio::test]
async fn switching_provider_clears_goal_in_same_batch_and_after_compaction() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let store_options = || goat2_thread_store::StoreOptions {
        compact_bytes: 8 * 1024,
        ..Default::default()
    };
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open_with_options(&path, store_options()).unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    add_instance(&host, "codex-2", true).await;
    let id = started_thread(&host).await;
    eventually("initial run", || idle(&host, &id)).await;
    let goal: goat2_contracts::ProviderGoal =
        serde_json::from_value(serde_json::json!({"objective":"Ship", "status":"paused"})).unwrap();
    assert!(fake.emit(
        &id,
        goat2_host::engine::EngineEvent::GoalUpdated { goal: Some(goal) }
    ));
    eventually("goal recorded", || {
        host.store()
            .card(&id)
            .is_some_and(|card| card.goal.is_some())
    })
    .await;
    host.command(change(&id, "switch-goal", "codex-2"))
        .await
        .unwrap();
    assert_eq!(host.store().card(&id).unwrap().goal, None);
    let lines = host.store().read_after(&id, 0).unwrap();
    let switch = lines
        .iter()
        .position(|line| matches!(line.event, LogEvent::ProviderSwitched(_)))
        .unwrap();
    assert!(
        matches!(&lines[switch + 1].event, LogEvent::GoalUpdated(change) if change.goal.is_none())
    );
    assert_eq!(lines[switch + 1].seq, lines[switch].seq + 1);
    assert_eq!(lines[switch + 1].v, 3);
    let clear_seq = lines[switch + 1].seq;
    let LogEvent::ThreadCreated(created) = &lines[0].event else {
        panic!("expected creation line");
    };
    let (mut replayed_card, mut replayed_fold) = goat2_thread_store::fold::initial(
        &id,
        created,
        &host.store().card(&id).unwrap().epoch,
        lines[0].seq,
        &lines[0].at,
    );
    for line in &lines[1..] {
        goat2_thread_store::fold::apply(&mut replayed_card, &mut replayed_fold, line);
    }
    assert_eq!(replayed_card.goal, None);
    host.command(send_text(&id, "after-goal-switch", &"x".repeat(10_000)))
        .await
        .unwrap();
    eventually("next run", || idle_after(&host, &id, 2)).await;
    let thread_dir = path.join("threads").join(id.as_str());
    eventually("compaction past goal clear", || {
        let segment_exists = std::fs::read_dir(&thread_dir).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".jsonl.zst")
        });
        let checkpoint = std::fs::read_to_string(thread_dir.join("goat.jsonl"))
            .ok()
            .and_then(|text| {
                text.lines()
                    .nth(1)
                    .and_then(|line| serde_json::from_str::<goat2_contracts::LogLine>(line).ok())
            });
        segment_exists
            && checkpoint.is_some_and(|line| {
                matches!(line.event, LogEvent::Checkpoint(_)) && line.seq > clear_seq
            })
    })
    .await;
    host.shutdown().await;
    drop(host);
    std::fs::remove_file(path.join("cards.sqlite")).unwrap();
    std::fs::remove_file(thread_dir.join("card.json")).unwrap();
    let (reopened, _) = LaneAStore::open_with_options(&path, store_options()).unwrap();
    assert_eq!(reopened.card(&id).unwrap().goal, None);
}

#[tokio::test]
async fn an_idle_started_thread_switches_and_the_handoff_waits() {
    let (host, fake, _dir) = setup(FakeScript::default()).await;
    let id = started_thread(&host).await;
    eventually("first run done", || idle(&host, &id)).await;
    host.command(change(&id, "switch", "codex-2"))
        .await
        .unwrap();
    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.provider_instance_id.to_string(), "codex-2");
    assert!(
        card.engine_ref.is_none(),
        "the old native session never resumes"
    );
    let pending = card.handoff_pending.expect("handoff pending");
    let switched = switches(&host, &id);
    assert_eq!(switched.len(), 1);
    assert_eq!(switched[0].context_handoff_id, pending.context_handoff_id);
    assert_eq!(switched[0].from_provider_instance_id.to_string(), "codex");
    assert!(
        fake.calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Shutdown { thread_id } if *thread_id == id)),
        "the old instance's session ended"
    );
    // Switching back while the first handoff is still pending supersedes it cleanly (A -> B -> A).
    host.command(change(&id, "again", "codex")).await.unwrap();
    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.provider_instance_id.to_string(), "codex");
    assert!(card.engine_ref.is_none());
    let second_pending = card.handoff_pending.expect("superseded handoff pending");
    assert_ne!(
        second_pending.context_handoff_id,
        pending.context_handoff_id
    );
    assert_eq!(switches(&host, &id).len(), 2);
}

#[tokio::test]
async fn a_switch_during_a_run_stops_cleanly_and_delivers_handoff_without_wedging() {
    let script = FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    };
    let (host, fake, _dir) = setup(script).await;
    let id = started_thread(&host).await;
    eventually("running", || fake.active_turn(&id).is_some()).await;
    let before = host.store().card(&id).unwrap().engine.runtime_mode;
    let wanted = if before == goat2_contracts::RuntimeMode::FullAccess {
        goat2_contracts::RuntimeMode::ApprovalRequired
    } else {
        goat2_contracts::RuntimeMode::FullAccess
    };
    let mut frame = change(&id, "switch", "codex-2");
    if let ClientFrame::ChangeThread { runtime_mode, .. } = &mut frame {
        *runtime_mode = Some(wanted.clone());
    }
    host.command(frame).await.unwrap();

    // The active run was cleanly interrupted, the provider switched immediately, and accompanying
    // settings applied without wedging `handoff_pending` or leaving running items dangling.
    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.provider_instance_id.to_string(), "codex-2");
    assert_eq!(card.engine.runtime_mode, wanted);
    assert!(card.engine_ref.is_none());
    assert!(card.handoff_pending.is_some());
    assert!(host.running_items(&id).is_empty());
    assert_eq!(switches(&host, &id).len(), 1);
    assert!(idle(&host, &id));

    // Next turn runs on codex-2, delivers the handoff context, and clears `handoff_pending`.
    host.command(send_text(
        &id,
        "after-mid-run-switch",
        "continue on codex-2",
    ))
    .await
    .unwrap();
    eventually("run 2 active on codex-2", || {
        fake.active_turn(&id).is_some()
    })
    .await;
    fake.finish_turn(&id, "codex-2 reply");
    eventually("run 2 done", || idle_after(&host, &id, 2)).await;

    assert!(host.store().card(&id).unwrap().handoff_pending.is_none());
    assert!(host.running_items(&id).is_empty());
    let items = handoff_items(&host, &id);
    assert_eq!(items.len(), 1);
    assert!(matches!(
        &items[0].body,
        TurnItemBody::Handoff {
            handoff_status: HandoffStatus::Ready,
            ..
        }
    ));
    let last_prompt = fake.turn_texts(&id).pop().unwrap();
    assert!(last_prompt.contains("Context handoff (full_thread_summary):"));
    assert!(last_prompt.contains("hello"));
    assert!(last_prompt.ends_with("\n\nUser message:\ncontinue on codex-2"));
}

/// A native fork has an engine ref before its first input; the store counts that as started
/// (lane A 0c0e297e55a), so it moves like any started thread and is not fenced.
#[tokio::test]
async fn a_native_fork_without_input_switches() {
    let (host, fake, _dir) = setup(FakeScript::default()).await;
    let source = started_thread(&host).await;
    eventually("first run done", || idle(&host, &source)).await;
    let engine = host.store().card(&source).unwrap().engine;
    let id = ThreadId::new("native-fork");
    host.store()
        .create(
            &id,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "fork".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: Some(goat2_contracts::EngineRef {
                    driver: goat2_contracts::EngineDriver::Codex,
                    id: "native-target".into(),
                }),
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine,
                follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    host.command(change(&id, "switch", "codex-2"))
        .await
        .unwrap();
    assert_eq!(switches(&host, &id).len(), 1);
    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.provider_instance_id.to_string(), "codex-2");
    assert_eq!(card.engine_ref, None);
    // Not fenced: the fork's first input runs on the new instance.
    host.command(send(&id, "first")).await.unwrap();
    eventually("fork ran on codex-2", || {
        fake.start_targets()
            .last()
            .cloned()
            .flatten()
            .is_some_and(|t| t.instance_id.to_string() == "codex-2")
    })
    .await;
}

#[tokio::test]
async fn without_handoff_support_the_provider_stays_locked() {
    let (host, fake, _dir) = setup(FakeScript::default()).await;
    let mut caps = goat2_host::engine::codex::codex_capabilities();
    caps.sessions.supports_provider_switching_via_handoff = false;
    fake.set_capabilities(caps);
    let id = started_thread(&host).await;
    eventually("first run done", || idle(&host, &id)).await;
    let refused = host
        .command(change(&id, "switch", "codex-2"))
        .await
        .unwrap_err();
    assert_eq!(
        refused.message,
        "This thread runs on Codex. Start a new thread to use Codex (Account 2)."
    );
    assert!(switches(&host, &id).is_empty());
}

#[tokio::test]
async fn a_turned_off_target_is_refused() {
    let (host, _fake, _dir) = setup(FakeScript::default()).await;
    add_instance(&host, "codex-2", false).await;
    let id = started_thread(&host).await;
    eventually("first run done", || idle(&host, &id)).await;
    let refused = host
        .command(change(&id, "switch", "codex-2"))
        .await
        .unwrap_err();
    assert_eq!(
        refused.message,
        "provider codex-2 is turned off in settings"
    );
    assert!(switches(&host, &id).is_empty());
}

async fn setup_two_drivers(
    codex_script: FakeScript,
    claude_script: FakeScript,
) -> (Host, FakeEngine, FakeEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let codex = FakeEngine::new(codex_script);
    let claude = FakeEngine::new(claude_script);
    claude.set_driver(EngineDriver::ClaudeAgent);
    claude.set_capabilities(goat2_host::engine::codex::codex_capabilities());
    let factories: BTreeMap<String, Arc<dyn goat2_host::engine::EngineFactory>> = [
        (
            "codex".to_owned(),
            Arc::new(codex.clone()) as Arc<dyn goat2_host::engine::EngineFactory>,
        ),
        (
            "claudeAgent".to_owned(),
            Arc::new(claude.clone()) as Arc<dyn goat2_host::engine::EngineFactory>,
        ),
    ]
    .into();
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (host, codex, claude, dir)
}

fn send_text(id: &ThreadId, key: &str, text: &str) -> ClientFrame {
    ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id: id.clone(),
        text: text.into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    }
}

fn change_model(id: &ThreadId, key: &str, instance: &str, model: &str) -> ClientFrame {
    ClientFrame::ChangeThread {
        machine: None,
        interaction_mode: None,
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id: id.clone(),
        model_selection: Some(ModelSelection {
            instance_id: instance.into(),
            model: model.into(),
            options: None,
        }),
        runtime_mode: None,
        follow_up_mode: None,
    }
}

fn handoff_items(host: &Host, id: &ThreadId) -> Vec<TurnItem> {
    host.store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::ItemCompleted(done)
                if matches!(done.item.body, TurnItemBody::Handoff { .. }) =>
            {
                Some(done.item)
            }
            _ => None,
        })
        .collect()
}

fn idle_after(host: &Host, id: &ThreadId, runs: u64) -> bool {
    host.store()
        .fold(id)
        .is_some_and(|f| f.active_run_id.is_none() && f.counters.runs >= runs)
}

#[tokio::test]
async fn h2_delivers_redacted_handoff_across_drivers_clears_pending_and_allows_next_switch() {
    let manual = FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    };
    let (host, codex, claude, _dir) = setup_two_drivers(manual.clone(), manual).await;
    let _secret_guard = host.register_approval_value("LIVE_SECRET_CANARY_8842");

    // Run 1 + Run 2 on codex (including both a live secret and a Bearer credential).
    let id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            interaction_mode: None,
            context_records: None,
            attachments: None,
            machine: None,
            project_id: None,
            req_id: "r".into(),
            client_request_id: "start".into(),
            kind: ThreadKind::User,
            title: Some("h2-cross".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some(
                "First prompt with LIVE_SECRET_CANARY_8842 and Authorization: Bearer sk-testtoken999999"
                    .into(),
            ),
            mode: None,
            workspace_strategy: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("run 1 active", || codex.active_turn(&id).is_some()).await;
    codex.finish_turn(&id, "codex answer");
    eventually("run 1 done", || idle_after(&host, &id, 1)).await;

    host.command(send_text(&id, "m2", "Second prompt on codex"))
        .await
        .unwrap();
    eventually("run 2 active", || codex.active_turn(&id).is_some()).await;
    codex.finish_turn(&id, "second codex reply");
    eventually("run 2 done", || idle_after(&host, &id, 2)).await;

    // Switch to claudeAgent.
    host.command(change_model(
        &id,
        "to-claude",
        "claudeAgent",
        "claude-sonnet-5-5",
    ))
    .await
    .unwrap();
    let pending_id = host
        .store()
        .card(&id)
        .unwrap()
        .handoff_pending
        .expect("pending handoff")
        .context_handoff_id;

    // Run 3 on claudeAgent delivers the redacted context handoff.
    host.command(send_text(&id, "m3", "Continue on Claude"))
        .await
        .unwrap();
    eventually("run 3 active on claude", || {
        claude.active_turn(&id).is_some()
    })
    .await;
    claude.finish_turn(&id, "claude answer");
    eventually("run 3 done", || idle_after(&host, &id, 3)).await;

    let claude_turns = claude.turn_texts(&id);
    assert_eq!(claude_turns.len(), 1);
    let delivered_prompt = &claude_turns[0];
    assert!(
        delivered_prompt.contains("Context handoff (full_thread_summary):"),
        "{delivered_prompt}"
    );
    assert!(
        delivered_prompt.contains("Covered app runs: 1-2."),
        "{delivered_prompt}"
    );
    assert!(delivered_prompt.contains("codex answer"));
    assert!(delivered_prompt.contains("Second prompt on codex"));
    assert!(delivered_prompt.ends_with("\n\nUser message:\nContinue on Claude"));
    assert!(
        !delivered_prompt.contains("LIVE_SECRET_CANARY_8842"),
        "live secret leaked to target engine"
    );
    assert!(
        !delivered_prompt.contains("sk-testtoken999999"),
        "bearer credential leaked to target engine"
    );

    // Durable handoff item clears pendingHandoff and matches contract fields.
    assert!(host.store().card(&id).unwrap().handoff_pending.is_none());
    assert!(host.store().fold(&id).unwrap().pending_handoff.is_none());
    let items = handoff_items(&host, &id);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].status, TurnItemStatus::Completed);
    match &items[0].body {
        TurnItemBody::Handoff {
            context_handoff_id,
            from_provider_instance_ids,
            to_provider_instance_id,
            from_model_selections,
            to_model,
            covered_run_ordinals,
            summary,
            handoff_status,
            ..
        } => {
            assert_eq!(*context_handoff_id, pending_id);
            assert_eq!(from_provider_instance_ids.len(), 1);
            assert_eq!(from_provider_instance_ids[0].as_str(), "codex");
            assert_eq!(to_provider_instance_id.as_str(), "claudeAgent");
            assert_eq!(
                from_model_selections.as_ref().map(|v| v[0].model.as_str()),
                Some("gpt-6.1-terra")
            );
            assert_eq!(to_model.as_deref(), Some("claude-sonnet-5-5"));
            assert_eq!(
                *covered_run_ordinals,
                Some(CoveredRunOrdinals { from: 1, to: 2 })
            );
            assert_eq!(*handoff_status, HandoffStatus::Ready);
            let s = summary.as_deref().expect("summary stored");
            assert!(!s.contains("LIVE_SECRET_CANARY_8842"));
            assert!(!s.contains("sk-testtoken999999"));
        }
        other => panic!("expected handoff item, got {other:?}"),
    }

    // Run 4 on claudeAgent reuses the native session without repeating the handoff.
    host.command(send_text(&id, "m4", "Native follow-up"))
        .await
        .unwrap();
    eventually("run 4 active on claude", || {
        claude.active_turn(&id).is_some()
    })
    .await;
    claude.finish_turn(&id, "claude followup answer");
    eventually("run 4 done", || idle_after(&host, &id, 4)).await;
    let claude_turns = claude.turn_texts(&id);
    assert_eq!(claude_turns.len(), 2);
    assert_eq!(claude_turns[1], "Native follow-up");

    // Now that the first handoff settled, switching back to codex succeeds and delivers runs 1-4.
    host.command(change_model(&id, "back-codex", "codex", "gpt-6.1-terra"))
        .await
        .unwrap();
    assert!(host.store().card(&id).unwrap().handoff_pending.is_some());
    host.command(send_text(&id, "m5", "Back on Codex"))
        .await
        .unwrap();
    eventually("run 5 active on codex", || codex.active_turn(&id).is_some()).await;
    codex.finish_turn(&id, "back on codex answer");
    eventually("run 5 done", || idle_after(&host, &id, 5)).await;
    let codex_turns = codex.turn_texts(&id);
    let back_prompt = codex_turns.last().unwrap();
    assert!(back_prompt.contains("Covered app runs: 1-4."));
    assert!(back_prompt.contains("claude answer"));
    assert!(back_prompt.ends_with("\n\nUser message:\nBack on Codex"));
    assert_eq!(handoff_items(&host, &id).len(), 2);
    assert!(host.store().card(&id).unwrap().handoff_pending.is_none());
}

#[tokio::test]
async fn h2_publishes_live_pending_item_while_start_turn_is_in_flight() {
    let (host, fake, _dir) = setup(FakeScript::default()).await;
    let id = started_thread(&host).await;
    eventually("run 1 done", || idle_after(&host, &id, 1)).await;

    host.command(change(&id, "switch", "codex-2"))
        .await
        .unwrap();
    let hold = fake.hold_all_turn_starts();
    host.command(send_text(&id, "m2", "deliver now"))
        .await
        .unwrap();

    eventually("start_turn held", || fake.turn_starts_held_by_all() == 1).await;
    let running = host.running_items(&id);
    assert!(
        running.iter().any(|item| matches!(
            &item.body,
            TurnItemBody::Handoff {
                handoff_status: HandoffStatus::Pending,
                ..
            } if item.status == TurnItemStatus::Running
        )),
        "expected live pending handoff item in running_items: {running:?}"
    );

    hold.release();
    eventually("run 2 done", || idle_after(&host, &id, 2)).await;
    assert!(host.running_items(&id).is_empty());
    assert!(host.store().card(&id).unwrap().handoff_pending.is_none());
    assert_eq!(handoff_items(&host, &id).len(), 1);
}

#[tokio::test]
async fn h2_declined_or_unknown_start_preserves_pending_handoff_and_retries_on_fresh_session() {
    for first_result in [
        TurnStartResult::Declined {
            reason: "temporary engine error".into(),
        },
        TurnStartResult::Unknown {
            reason: "connection lost before ack".into(),
        },
    ] {
        let (host, fake, _dir) = setup(FakeScript::default()).await;
        let id = started_thread(&host).await;
        eventually("run 1 done", || idle_after(&host, &id, 1)).await;

        host.command(change(&id, "switch", "codex-2"))
            .await
            .unwrap();
        let pending_id = host
            .store()
            .card(&id)
            .unwrap()
            .handoff_pending
            .unwrap()
            .context_handoff_id;

        fake.push_turn_result(&id, first_result);
        host.command(send_text(&id, "m2", "retry me"))
            .await
            .unwrap();
        eventually("run 2 settled with resend request", || {
            host.store().fold(&id).is_some_and(|f| {
                f.active_run_id.is_none()
                    && f.open_requests
                        .iter()
                        .any(|r| r.kind == goat2_contracts::RequestKind::Resend)
            })
        })
        .await;

        // Pending handoff MUST survive the declined/unknown start; no handoff item committed yet.
        assert_eq!(
            host.store()
                .card(&id)
                .unwrap()
                .handoff_pending
                .as_ref()
                .map(|p| &p.context_handoff_id),
            Some(&pending_id)
        );
        assert!(handoff_items(&host, &id).is_empty());
        assert!(host.running_items(&id).is_empty());

        // Resolve the resend request -> retry starts a FRESH session (resume: None) and delivers.
        let req_id = host
            .store()
            .fold(&id)
            .unwrap()
            .open_requests
            .into_iter()
            .find(|r| r.kind == goat2_contracts::RequestKind::Resend)
            .unwrap()
            .request_id;
        let starts_before = fake
            .calls()
            .iter()
            .filter(|c| matches!(c, FakeCall::Start { thread_id, .. } if *thread_id == id))
            .count();

        host.command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: "resend-ok".into(),
            thread_id: id.clone(),
            request_id: req_id,
            outcome: RequestOutcome::Resend,
            option_id: None,
            text: None,
            answers: None,
        })
        .await
        .unwrap();
        eventually("run 3 done", || idle_after(&host, &id, 3)).await;

        let starts: Vec<_> = fake
            .calls()
            .into_iter()
            .filter_map(|c| match c {
                FakeCall::Start {
                    thread_id, resume, ..
                } if thread_id == id => Some(resume),
                _ => None,
            })
            .collect();
        assert_eq!(starts.len(), starts_before + 1);
        assert!(
            starts.last().unwrap().is_none(),
            "retry while handoff is pending must start a fresh session (resume: None)"
        );

        assert!(host.store().card(&id).unwrap().handoff_pending.is_none());
        let items = handoff_items(&host, &id);
        assert_eq!(items.len(), 1);
        assert!(matches!(
            &items[0].body,
            TurnItemBody::Handoff {
                handoff_status: HandoffStatus::Ready,
                ..
            }
        ));
        let last_prompt = fake.turn_texts(&id).pop().unwrap();
        assert!(last_prompt.contains("Context handoff (full_thread_summary):"));
        assert!(last_prompt.ends_with("\n\nUser message:\nretry me"));
    }
}

#[tokio::test]
async fn pi_and_omo_leading_space_compact_defers_handoff() {
    for driver in [EngineDriver::Pi, EngineDriver::Omo] {
        let (host, fake, _dir) = setup(FakeScript::default()).await;
        let id = started_thread(&host).await;
        eventually("run 1 done", || idle_after(&host, &id, 1)).await;
        fake.set_driver(driver);
        host.command(change(&id, "switch", "codex-2"))
            .await
            .unwrap();
        host.command(send_text(&id, "compact", "  /compact"))
            .await
            .unwrap();
        eventually("compact done", || idle_after(&host, &id, 2)).await;
        assert_eq!(fake.turn_texts(&id).last().unwrap(), "  /compact");
        assert!(host.store().card(&id).unwrap().handoff_pending.is_some());
        assert!(handoff_items(&host, &id).is_empty());
        host.command(send_text(&id, "next", "actual question"))
            .await
            .unwrap();
        eventually("next done", || idle_after(&host, &id, 3)).await;
        assert!(
            fake.turn_texts(&id)
                .last()
                .unwrap()
                .contains("Context handoff (full_thread_summary):")
        );
        assert!(host.store().card(&id).unwrap().handoff_pending.is_none());
    }
}

#[tokio::test]
async fn h2_defers_inline_handoff_for_compact_slash_command_until_next_regular_turn() {
    let (host, fake, _dir) = setup(FakeScript::default()).await;
    let id = started_thread(&host).await;
    eventually("run 1 done", || idle_after(&host, &id, 1)).await;

    host.command(change(&id, "switch", "codex-2"))
        .await
        .unwrap();
    host.command(send_text(&id, "compact", "/compact"))
        .await
        .unwrap();
    eventually("run 2 done", || idle_after(&host, &id, 2)).await;

    // `/compact` ran cleanly without handoff prepending, and pending_handoff stayed pending.
    assert_eq!(fake.turn_texts(&id).last().unwrap(), "/compact");
    assert!(host.store().card(&id).unwrap().handoff_pending.is_some());
    assert!(handoff_items(&host, &id).is_empty());

    // Next regular prompt receives the deferred handoff and clears pending_handoff.
    host.command(send_text(&id, "next", "actual question"))
        .await
        .unwrap();
    eventually("run 3 done", || idle_after(&host, &id, 3)).await;
    let prompt = fake.turn_texts(&id).pop().unwrap();
    assert!(prompt.contains("Context handoff (full_thread_summary):"));
    assert!(prompt.ends_with("\n\nUser message:\nactual question"));
    assert!(host.store().card(&id).unwrap().handoff_pending.is_none());
    assert_eq!(handoff_items(&host, &id).len(), 1);
}

#[tokio::test]
async fn h2_failed_handoff_preparation_records_failed_item_and_lets_run_continue() {
    let (host, fake, dir) = setup(FakeScript::default()).await;
    let id = started_thread(&host).await;
    eventually("run 1 done", || idle_after(&host, &id, 1)).await;

    // Append an item backed by a small blob, then delete the blob file to induce a read failure
    // during handoff preparation.
    let blob_rel = "blobs/missing-handoff-blob.txt";
    let run_id = host.store().latest_run_started(&id).unwrap().unwrap();
    let blob_path = dir.path().join("threads").join(id.as_str()).join(blob_rel);
    std::fs::create_dir_all(blob_path.parent().unwrap()).unwrap();
    std::fs::write(&blob_path, "small blob payload").unwrap();
    host.store()
        .append(
            &id,
            vec![LogEvent::ItemCompleted(Box::new(
                goat2_contracts::ItemCompleted {
                    run_id: run_id.clone(),
                    item: TurnItem {
                        id: goat2_contracts::ItemId::new("small-blob-asst"),
                        thread_id: id.clone(),
                        run_id: Some(run_id),
                        provider_thread_id: None,
                        provider_turn_id: None,
                        native_item_ref: None,
                        parent_item_id: None,
                        ordinal: 2,
                        status: TurnItemStatus::Completed,
                        title: None,
                        started_at: None,
                        completed_at: Some("2026-12-01T00:00:00Z".into()),
                        updated_at: "2026-12-01T00:00:00Z".into(),
                        body: TurnItemBody::AssistantMessage {
                            phase: Some(goat2_contracts::AssistantMessagePhase::FinalAnswer),
                            delivery: None,
                            message_id: goat2_contracts::MessageId::new("small-blob-msg"),
                            text: "preview".into(),
                            attachments: None,
                            streaming: false,
                        },
                    },
                    blob: Some(goat2_contracts::BlobRef {
                        path: blob_rel.into(),
                        size_bytes: "small blob payload".len() as u64,
                    }),
                    full_item: None,
                    engine_locator: None,
                },
            ))],
        )
        .unwrap();
    std::fs::remove_file(&blob_path).unwrap();

    host.command(change(&id, "switch", "codex-2"))
        .await
        .unwrap();
    host.command(send_text(&id, "m2", "go anyway"))
        .await
        .unwrap();
    eventually("run 2 done", || idle_after(&host, &id, 2)).await;

    // The run went on cleanly without handoff context, the move stayed on codex-2, and a failed
    // handoff item settled pendingHandoff.
    assert_eq!(fake.turn_texts(&id).last().unwrap(), "go anyway");
    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.provider_instance_id.as_str(), "codex-2");
    assert!(card.handoff_pending.is_none());
    let items = handoff_items(&host, &id);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].status, TurnItemStatus::Failed);
    assert!(matches!(
        &items[0].body,
        TurnItemBody::Handoff {
            handoff_status: HandoffStatus::Failed,
            summary: Some(s),
            ..
        } if s.contains("Context handoff failed:")
    ));
}

#[tokio::test]
async fn h2_pending_handoff_survives_host_restart_and_delivers_on_reopened_host() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let id = {
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = LaneAStore::open(&path).unwrap();
        let stall = StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let host = Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        add_instance(&host, "codex-2", true).await;

        let id = started_thread(&host).await;
        eventually("run 1 done", || idle_after(&host, &id, 1)).await;
        host.command(change(&id, "switch", "codex-2"))
            .await
            .unwrap();
        assert!(host.store().card(&id).unwrap().handoff_pending.is_some());
        host.shutdown().await;
        id
    };

    // Reopen on the same data_dir with a fresh Host & FakeEngine.
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 2, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake2 = FakeEngine::new(FakeScript::default());
    let host2 = Host::open(opts, Arc::new(store), Arc::new(fake2.clone()), stall).unwrap();
    host2.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host2.start(&[]).await.unwrap();

    assert!(host2.store().card(&id).unwrap().handoff_pending.is_some());
    host2
        .command(send_text(&id, "after-restart", "continue after reboot"))
        .await
        .unwrap();
    eventually("run 2 done after restart", || idle_after(&host2, &id, 2)).await;

    let prompt = fake2.turn_texts(&id).pop().unwrap();
    assert!(prompt.contains("Context handoff (full_thread_summary):"));
    assert!(prompt.contains("hello"));
    assert!(prompt.ends_with("\n\nUser message:\ncontinue after reboot"));
    assert!(host2.store().card(&id).unwrap().handoff_pending.is_none());
    assert_eq!(handoff_items(&host2, &id).len(), 1);
    host2.shutdown().await;
}

#[tokio::test]
async fn g9_refusal_stays_intact_when_either_driver_lacks_handoff_support() {
    // Case 1: source supports handoff, target does NOT.
    {
        let (host, _codex, claude, _dir) =
            setup_two_drivers(FakeScript::default(), FakeScript::default()).await;
        let mut caps = goat2_host::engine::codex::codex_capabilities();
        caps.sessions.supports_provider_switching_via_handoff = false;
        claude.set_capabilities(caps);

        let id = started_thread(&host).await;
        eventually("run 1 done", || idle_after(&host, &id, 1)).await;
        let refused = host
            .command(change_model(
                &id,
                "to-claude",
                "claudeAgent",
                "claude-sonnet-5-5",
            ))
            .await
            .unwrap_err();
        assert_eq!(
            refused.message,
            "This thread runs on Codex. Start a new thread to use Claude."
        );
        assert!(switches(&host, &id).is_empty());
    }
    // Case 2: source does NOT support handoff, target DOES.
    {
        let (host, codex, _claude, _dir) =
            setup_two_drivers(FakeScript::default(), FakeScript::default()).await;
        let mut caps = goat2_host::engine::codex::codex_capabilities();
        caps.sessions.supports_provider_switching_via_handoff = false;
        codex.set_capabilities(caps);

        let id = started_thread(&host).await;
        eventually("run 1 done", || idle_after(&host, &id, 1)).await;
        let refused = host
            .command(change_model(
                &id,
                "to-claude",
                "claudeAgent",
                "claude-sonnet-5-5",
            ))
            .await
            .unwrap_err();
        assert_eq!(
            refused.message,
            "This thread runs on Codex. Start a new thread to use Claude."
        );
        assert!(switches(&host, &id).is_empty());
    }
}

#[tokio::test]
async fn ws_providers_frame_advertises_provider_handoff_matching_host_options() {
    for enabled in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            provider_handoff: enabled,
            ..HostOptions::new(path.clone(), 1, "ws-token".into(), "/tmp".into())
        };
        let (store, _) = LaneAStore::open(&path).unwrap();
        let stall = StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let host = Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = goat2_host::ws::router(Arc::new(host.clone()));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let (mut ws, _) =
            tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token=ws-token"))
                .await
                .unwrap();
        ws.send(Message::text(
            serde_json::json!({"type": "subscribe_providers", "subId": "p"}).to_string(),
        ))
        .await
        .unwrap();
        let start = Instant::now();
        let frame = loop {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "timed out waiting for providers frame"
            );
            let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let Message::Text(text) = msg else {
                continue;
            };
            let v: serde_json::Value = serde_json::from_str(&text).unwrap();
            if v["type"] == "providers" && v["subId"] == "p" {
                break v;
            }
        };
        if enabled {
            assert_eq!(frame["providerHandoff"], true, "{frame}");
        } else {
            assert!(
                frame.get("providerHandoff").is_none(),
                "providerHandoff must be omitted when false: {frame}"
            );
        }
        server.abort();
        host.shutdown().await;
    }
}

/// Consecutive switches A -> B -> C before sending a turn supersede cleanly without
/// `handoff_pending` conflict errors, preserve context from A, and settle to Ready on C.
#[tokio::test]
async fn consecutive_switches_a_to_b_to_c_and_back_to_a_preserve_context() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let codex = FakeEngine::new(FakeScript::default());
    let claude = FakeEngine::new(FakeScript::default());
    claude.set_driver(EngineDriver::ClaudeAgent);
    claude.set_capabilities(goat2_host::engine::codex::codex_capabilities());
    let grok = FakeEngine::new(FakeScript::default());
    grok.set_driver(EngineDriver::Grok);
    grok.set_capabilities(goat2_host::engine::codex::codex_capabilities());
    let factories: BTreeMap<String, Arc<dyn goat2_host::engine::EngineFactory>> = [
        (
            "codex".to_owned(),
            Arc::new(codex.clone()) as Arc<dyn goat2_host::engine::EngineFactory>,
        ),
        (
            "claudeAgent".to_owned(),
            Arc::new(claude.clone()) as Arc<dyn goat2_host::engine::EngineFactory>,
        ),
        (
            "grok".to_owned(),
            Arc::new(grok.clone()) as Arc<dyn goat2_host::engine::EngineFactory>,
        ),
    ]
    .into();
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    // Run 1 on A (codex).
    let id = started_thread(&host).await;
    eventually("run 1 done on codex", || idle_after(&host, &id, 1)).await;

    // Switch A -> B -> C before sending a turn.
    host.command(change_model(
        &id,
        "sw-b",
        "claudeAgent",
        "claude-sonnet-5-5",
    ))
    .await
    .unwrap();
    host.command(change_model(&id, "sw-c", "grok", "grok-4.6"))
        .await
        .unwrap();

    let card = host.store().card(&id).unwrap();
    assert_eq!(card.engine.provider_instance_id.as_str(), "grok");
    assert!(card.handoff_pending.is_some());
    assert!(claude.turn_texts(&id).is_empty());

    // Send turn on C (grok) -> receives context from A, Handoff transitions to Ready.
    host.command(send_text(&id, "m2", "continue on grok"))
        .await
        .unwrap();
    eventually("run 2 done on grok", || idle_after(&host, &id, 2)).await;

    let grok_prompt = grok.turn_texts(&id).pop().unwrap();
    assert!(grok_prompt.contains("Context handoff (full_thread_summary):"));
    assert!(grok_prompt.contains("hello"));
    assert!(grok_prompt.ends_with("\n\nUser message:\ncontinue on grok"));
    assert!(host.store().card(&id).unwrap().handoff_pending.is_none());
    let items = handoff_items(&host, &id);
    assert_eq!(items.len(), 1);
    match &items[0].body {
        TurnItemBody::Handoff {
            from_provider_instance_ids,
            to_provider_instance_id,
            handoff_status,
            ..
        } => {
            assert_eq!(from_provider_instance_ids[0].as_str(), "codex");
            assert_eq!(to_provider_instance_id.as_str(), "grok");
            assert_eq!(*handoff_status, HandoffStatus::Ready);
        }
        other => panic!("expected Handoff item, got {other:?}"),
    }

    // Switch C -> B -> C (back to C before sending a turn) -> works cleanly and preserves context.
    host.command(change_model(
        &id,
        "sw-b2",
        "claudeAgent",
        "claude-sonnet-5-5",
    ))
    .await
    .unwrap();
    host.command(change_model(&id, "sw-c2", "grok", "grok-4.6"))
        .await
        .unwrap();
    host.command(send_text(&id, "m3", "back on grok"))
        .await
        .unwrap();
    eventually("run 3 done on grok", || idle_after(&host, &id, 3)).await;

    let back_prompt = grok.turn_texts(&id).pop().unwrap();
    assert!(back_prompt.contains("Context handoff (full_thread_summary):"));
    assert!(back_prompt.contains("continue on grok"));
    assert!(back_prompt.ends_with("\n\nUser message:\nback on grok"));
    assert!(host.store().card(&id).unwrap().handoff_pending.is_none());
    assert_eq!(handoff_items(&host, &id).len(), 2);

    host.shutdown().await;
}

/// Target engine fails to open during a pending handoff -> no dangling live `Pending` item,
/// `handoff_pending` stays intact so conversation context is preserved (GOAT 1
/// ProviderHandoffPending.ts:17-27), and switching/retrying delivers the original context cleanly.
#[tokio::test]
async fn target_engine_open_failure_preserves_pending_handoff_and_keeps_thread_recoverable() {
    let failing_claude = FakeScript {
        fail_start: Some("claude binary unavailable".into()),
        ..FakeScript::default()
    };
    let (host, codex, _claude, _dir) =
        setup_two_drivers(FakeScript::default(), failing_claude).await;
    let id = started_thread(&host).await;
    eventually("run 1 done on codex", || idle_after(&host, &id, 1)).await;

    host.command(change_model(
        &id,
        "to-broken-claude",
        "claudeAgent",
        "claude-sonnet-5-5",
    ))
    .await
    .unwrap();
    assert!(host.store().card(&id).unwrap().handoff_pending.is_some());

    host.command(send_text(&id, "m2", "try broken target"))
        .await
        .unwrap();
    eventually("run 2 failed with resend request", || {
        host.store().fold(&id).is_some_and(|f| {
            f.active_run_id.is_none()
                && f.counters.runs >= 2
                && f.open_requests
                    .iter()
                    .any(|r| r.kind == goat2_contracts::RequestKind::Resend)
        })
    })
    .await;

    // No dangling live Pending item, and pending_handoff remains intact so context is never lost.
    assert!(host.running_items(&id).is_empty());
    assert!(host.store().card(&id).unwrap().handoff_pending.is_some());
    assert!(handoff_items(&host, &id).is_empty());

    // Thread stays fully recoverable: drop the held input, switch back to codex, and run a turn
    // which delivers the preserved conversation context from run 1.
    let req_id = host
        .store()
        .fold(&id)
        .unwrap()
        .open_requests
        .into_iter()
        .find(|r| r.kind == goat2_contracts::RequestKind::Resend)
        .unwrap()
        .request_id;
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "r".into(),
        client_request_id: "drop-failed".into(),
        thread_id: id.clone(),
        request_id: req_id,
        outcome: RequestOutcome::Dropped,
        option_id: None,
        text: None,
        answers: None,
    })
    .await
    .unwrap();

    host.command(change_model(&id, "recover-codex", "codex", "gpt-6.1-terra"))
        .await
        .unwrap();
    host.command(send_text(&id, "m3", "recovered on codex"))
        .await
        .unwrap();
    eventually("run 3 done on codex", || idle_after(&host, &id, 3)).await;
    assert!(host.store().card(&id).unwrap().handoff_pending.is_none());
    let prompt = codex.turn_texts(&id).pop().unwrap();
    assert!(
        prompt.contains("fake reply: hello"),
        "expected preserved run 1 context, got: {prompt}"
    );
    assert!(prompt.ends_with("\n\nUser message:\nrecovered on codex"));
    let items = handoff_items(&host, &id);
    assert_eq!(items.len(), 1);
    assert!(matches!(
        &items[0].body,
        TurnItemBody::Handoff {
            handoff_status: HandoffStatus::Ready,
            ..
        }
    ));

    host.shutdown().await;
}

/// `RefusedUnowned` during handoff delivery clears the live `Pending` item (never dangling) while
/// preserving `handoff_pending` so the next turn still receives the earlier conversation context.
#[tokio::test]
async fn refused_unowned_during_handoff_clears_live_pending_and_delivers_context_on_next_turn() {
    let (host, fake, _dir) = setup(FakeScript::default()).await;
    let id = started_thread(&host).await;
    eventually("run 1 done", || idle_after(&host, &id, 1)).await;

    host.command(change(&id, "switch", "codex-2"))
        .await
        .unwrap();
    fake.push_turn_result(
        &id,
        TurnStartResult::RefusedUnowned {
            reason: "unowned native turn active".into(),
        },
    );
    host.command(send_text(&id, "m2", "refused start"))
        .await
        .unwrap();
    eventually("run 2 done", || idle_after(&host, &id, 2)).await;

    // Live Pending item cleared; pending_handoff preserved so run 1's context is not lost.
    assert!(host.running_items(&id).is_empty());
    assert!(host.store().card(&id).unwrap().handoff_pending.is_some());
    assert!(handoff_items(&host, &id).is_empty());

    // Next turn on codex-2 delivers the preserved handoff context and settles Ready.
    host.command(send_text(&id, "m3", "follow-up works"))
        .await
        .unwrap();
    eventually("run 3 done", || idle_after(&host, &id, 3)).await;
    assert!(host.store().card(&id).unwrap().handoff_pending.is_none());
    let prompt = fake.turn_texts(&id).pop().unwrap();
    assert!(
        prompt.contains("fake reply: hello"),
        "expected preserved run 1 context on retry, got: {prompt}"
    );
    assert!(prompt.ends_with("\n\nUser message:\nfollow-up works"));
    let items = handoff_items(&host, &id);
    assert_eq!(items.len(), 1);
    assert!(matches!(
        &items[0].body,
        TurnItemBody::Handoff {
            handoff_status: HandoffStatus::Ready,
            ..
        }
    ));

    host.shutdown().await;
}
