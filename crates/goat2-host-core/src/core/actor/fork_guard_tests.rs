use super::*;
use crate::api::WsHost;
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};
use std::sync::Arc;
use std::time::Duration;

fn queued_plan_fixture(starts_run: bool) -> (tempfile::TempDir, Host, FakeEngine, ThreadId) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let id = ThreadId::new("probe-pending-plan");
    let fixture: ThreadCard = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    let mut engine = fixture.engine;
    engine.provider_instance_id = "codex".into();
    engine.model_selection.instance_id = "codex".into();
    engine.interaction_mode = Some(goat2_contracts::ProviderInteractionMode::Plan);
    engine.cwd = "/tmp".into();
    store
        .create(
            &id,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "plan".into(),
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
                engine,
                follow_up_mode: FollowUpMode::Followup,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    store
        .append(
            &id,
            vec![LogEvent::InputAccepted(InputAccepted {
                input_id: InputId::new("pending"),
                from: InputSource::User,
                mode: InputMode::Followup,
                text: "queued".into(),
                attachments: vec![],
                context_records: vec![],
                client_request_id: "pending".into(),
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                kind: None,
                source: None,
                request_hash: None,
                starts_run,
                model_override: None,
                quoted_message: None,
                trigger: None,
            })],
        )
        .unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    fake.set_supports_plan_mode(true);
    fake.set_probe(Ok(serde_json::from_value(serde_json::json!({
        "installed":true,"version":"1","status":"ready",
        "auth":{"status":"authenticated"},"models":[],"checkedAt":"2026-12-02T00:00:00Z"
    }))
    .unwrap()));
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.plan_mode_enabled = true;
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    (dir, host, fake, id)
}

async fn wait_for_probe(fake: &FakeEngine) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.probes() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("probe started");
}

#[tokio::test]
async fn queued_start_probes_unknown_plan_support_before_admission() {
    for supported in [true, false] {
        let (_dir, host, fake, id) = queued_plan_fixture(false);
        fake.set_supports_plan_mode(supported);
        host.set_queue_held(&id, true);
        host.start(&[]).await.unwrap();
        let result = host.start_queued_input(&id, &InputId::new("pending")).await;
        assert!(fake.probes() > 0, "unknown support must be probed");
        if supported {
            assert!(result.is_ok(), "supported Plan was refused: {result:?}");
        } else {
            let refusal = result.unwrap_err();
            assert_eq!(refusal.code, Reason::NotAllowed);
            assert!(refusal.message.contains("plan_mode_unsupported"));
            assert!(!fake.calls().iter().any(|c| matches!(c, crate::engine::fake::FakeCall::Turn { thread_id, .. } if thread_id == &id)));
        }
        host.shutdown().await;
    }
}

#[tokio::test]
async fn queued_start_rechecks_cancel_after_probe_without_blocking_actor() {
    let (_dir, host, fake, id) = queued_plan_fixture(false);
    host.set_queue_held(&id, true);
    host.start(&[]).await.unwrap();
    let stop = serde_json::json!({"type":"stop_thread","reqId":"r","clientRequestId":"stop","threadId":id});
    host.command(serde_json::from_value(stop).unwrap())
        .await
        .unwrap();
    let hold = fake.hold_probes();
    let pending_host = host.clone();
    let pending_id = id.clone();
    let start = tokio::spawn(async move {
        pending_host
            .start_queued_input(&pending_id, &InputId::new("pending"))
            .await
    });
    wait_for_probe(&fake).await;
    let cancel = serde_json::json!({"type":"cancel_queued","reqId":"r","clientRequestId":"cancel","threadId":id,"inputId":"pending"});
    tokio::time::timeout(
        Duration::from_secs(3),
        host.command(serde_json::from_value(cancel).unwrap()),
    )
    .await
    .expect("cancel progresses while probe is held")
    .unwrap();
    hold.release();
    let refusal = tokio::time::timeout(Duration::from_secs(10), start)
        .await
        .expect("start completes")
        .unwrap()
        .unwrap_err();
    // An empty queue no longer retains its persisted Stop hold.
    assert_eq!(refusal.code, Reason::ThreadRunning);
    assert!(!fake.calls().iter().any(
        |c| matches!(c, crate::engine::fake::FakeCall::Turn { thread_id, .. } if thread_id == &id)
    ));
    host.shutdown().await;
}

#[tokio::test]
async fn held_plan_probe_leaves_actor_and_command_lock_available() {
    let (_dir, host, fake, id) = queued_plan_fixture(true);
    let hold = fake.hold_probes();
    host.start(&[]).await.unwrap();
    wait_for_probe(&fake).await;
    let stop = serde_json::json!({"type":"stop_thread","reqId":"r","clientRequestId":"stop-held","threadId":id});
    tokio::time::timeout(
        Duration::from_secs(2),
        host.command(serde_json::from_value(stop).unwrap()),
    )
    .await
    .expect("actor-mediated stop progresses during probe")
    .unwrap();
    let other = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"other","kind":"user","modelSelection":{"instanceId":"codex","model":"m"}});
    tokio::time::timeout(
        Duration::from_secs(2),
        host.command(serde_json::from_value(other).unwrap()),
    )
    .await
    .expect("unrelated command progresses during probe")
    .unwrap();
    hold.release();
    host.shutdown().await;
}

#[tokio::test]
async fn plan_probe_revalidates_thread_configuration_before_start() {
    let (_dir, host, fake, id) = queued_plan_fixture(true);
    let hold = fake.hold_probes();
    host.start(&[]).await.unwrap();
    wait_for_probe(&fake).await;
    let change = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":"change-held","threadId":id,"interactionMode":"default"});
    tokio::time::timeout(
        Duration::from_secs(2),
        host.command(serde_json::from_value(change).unwrap()),
    )
    .await
    .expect("configuration change progresses during probe")
    .unwrap();
    hold.release();
    tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let lines = host.inner.store.read_after(&id, 0).unwrap();
                if lines.iter().any(|line| matches!(&line.event, LogEvent::RunFinished(f) if f.reason.as_deref().is_some_and(|e| e.contains("configuration changed")))) { break; }
                tokio::task::yield_now().await;
            }
        }).await.expect("stale probe result rejected");
    assert!(!fake.calls().iter().any(
        |c| matches!(c, crate::engine::fake::FakeCall::Turn { thread_id, .. } if thread_id == &id)
    ));
    host.shutdown().await;
}

#[tokio::test]
async fn persisted_unsupported_plan_refuses_before_engine_and_default_recovers() {
    use crate::engine::{EngineFactory, fake::FakeCall};
    use goat2_contracts::{ClientFrame, ProviderInteractionMode, ProviderProbeResult, RuntimeMode};
    use std::collections::BTreeMap;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let fixture: ThreadCard = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    let mut ids = Vec::new();
    for (name, provider, legacy) in [
        ("opencode", "opencode", false),
        ("codex", "codex", false),
        ("legacy", "opencode", true),
    ] {
        let id = ThreadId::new(format!("persisted-plan-{name}"));
        let mut engine = fixture.engine.clone();
        engine.provider_instance_id = provider.into();
        engine.model_selection.instance_id = provider.into();
        engine.model_selection.options = legacy.then(|| {
            vec![goat2_contracts::ProviderOptionSelection {
                id: "interactionMode".into(),
                value: goat2_contracts::ProviderOptionSelectionValue::Text("plan".into()),
            }]
        });
        engine.interaction_mode = (!legacy).then_some(ProviderInteractionMode::Plan);
        engine.cwd = "/tmp".into();
        store
            .create(
                &id,
                goat2_contracts::ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: format!("stored {provider}"),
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
                    engine,
                    follow_up_mode: goat2_contracts::FollowUpMode::Followup,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
        ids.push(id);
    }
    store
        .append(
            &ids[2],
            vec![LogEvent::InputAccepted(InputAccepted {
                input_id: InputId::new("persisted-queued"),
                from: InputSource::User,
                mode: InputMode::Followup,
                text: "queued before restart".into(),
                attachments: vec![],
                context_records: vec![],
                client_request_id: "persisted-queued".into(),
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                kind: None,
                source: None,
                request_hash: None,
                starts_run: true,
                model_override: None,
                quoted_message: None,
                trigger: None,
            })],
        )
        .unwrap();
    store
        .append(
            &ids[1],
            vec![LogEvent::InputAccepted(InputAccepted {
                input_id: InputId::new("persisted-codex-plan"),
                from: InputSource::User,
                mode: InputMode::Followup,
                text: "queued Codex Plan before restart".into(),
                attachments: vec![],
                context_records: vec![],
                client_request_id: "persisted-codex-plan".into(),
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                kind: None,
                source: None,
                request_hash: None,
                starts_run: true,
                model_override: None,
                quoted_message: None,
                trigger: None,
            })],
        )
        .unwrap();
    drop(store);
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let probe: ProviderProbeResult = serde_json::from_value(serde_json::json!({
        "installed":true, "version":"1", "status":"ready", "auth":{"status":"authenticated"},
        "models":[], "checkedAt":"2026-12-02T00:00:00Z"
    }))
    .unwrap();
    let opencode = FakeEngine::new(FakeScript::default());
    opencode.set_probe(Ok(probe.clone()));
    opencode.set_supports_plan_mode(false);
    let codex = FakeEngine::new(FakeScript::default());
    codex.set_probe(Ok(probe));
    codex.set_supports_plan_mode(true);
    let factories: BTreeMap<String, Arc<dyn EngineFactory>> = [
        (
            "opencode".into(),
            Arc::new(opencode.clone()) as Arc<dyn EngineFactory>,
        ),
        (
            "codex".into(),
            Arc::new(codex.clone()) as Arc<dyn EngineFactory>,
        ),
    ]
    .into();
    let host = Host::open_with_factories(
        HostOptions {
            plan_mode_enabled: true,
            ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
        },
        store.clone(),
        factories,
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
            while !codex.calls().iter().any(
                |call| matches!(call, FakeCall::Turn { thread_id, input_ids, .. } if thread_id == &ids[1] && input_ids.iter().any(|id| id == "persisted-codex-plan")),
            ) {
                // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("queued Codex Plan reaches the engine without a provider refresh");
    let legacy_failure = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let lines = store.read_after(&ids[2], 0).unwrap();
            if let Some(reason) = lines.iter().find_map(|line| match &line.event {
                LogEvent::RunFinished(run) if run.outcome == RunOutcome::Failed => {
                    run.reason.clone()
                }
                _ => None,
            }) {
                break reason;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("queued legacy Plan run is refused");
    assert!(
        legacy_failure.starts_with("plan_mode_unsupported:") && legacy_failure.contains("opencode"),
        "{legacy_failure}"
    );
    assert_eq!(store.card(&ids[2]).unwrap().engine.interaction_mode, None);
    assert!(crate::core::is_plan_mode_card(
        &store.card(&ids[2]).unwrap()
    ));
    assert!(
        store
            .fold(&ids[2])
            .unwrap()
            .open_requests
            .iter()
            .any(|request| request.kind == RequestKind::Resend)
    );
    assert!(!opencode.calls().iter().any(|call| matches!(call, FakeCall::Start { thread_id, .. } | FakeCall::Turn { thread_id, .. } if thread_id == &ids[2])));
    let send = |id: ThreadId, key: &str| ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id: id,
        text: "work".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    };
    let refusal = host
        .command(send(ids[0].clone(), "opencode-plan-input"))
        .await
        .unwrap_err();
    assert_eq!(refusal.reason, "not_allowed");
    assert_eq!(refusal.code, Reason::NotAllowed.code());
    assert!(refusal.message.contains("opencode"), "{refusal:?}");
    assert_eq!(
        store.card(&ids[0]).unwrap().engine.interaction_mode,
        Some(ProviderInteractionMode::Plan)
    );
    assert!(!opencode.calls().iter().any(|call| matches!(call, FakeCall::Start { thread_id, .. } | FakeCall::Turn { thread_id, .. } if thread_id == &ids[0])));
    host.command(ClientFrame::ChangeThread {
        machine: None,
        req_id: "r".into(),
        client_request_id: "opencode-default".into(),
        thread_id: ids[0].clone(),
        model_selection: None,
        runtime_mode: Some(RuntimeMode::FullAccess),
        interaction_mode: Some(ProviderInteractionMode::Default),
        follow_up_mode: None,
    })
    .await
    .unwrap();
    host.command(send(ids[0].clone(), "opencode-default-input"))
        .await
        .unwrap();
    host.command(send(ids[1].clone(), "codex-plan-input"))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let opencode_started = opencode
                .calls()
                .iter()
                .any(|call| matches!(call, FakeCall::Turn {thread_id,..} if thread_id == &ids[0]));
            let codex_started = codex
                .calls()
                .iter()
                .any(|call| matches!(call, FakeCall::Turn {thread_id,..} if thread_id == &ids[1]));
            if opencode_started && codex_started {
                break;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Default opencode and supported Plan codex start");
    assert_eq!(
        store.card(&ids[0]).unwrap().engine.interaction_mode,
        Some(ProviderInteractionMode::Default)
    );
    assert_eq!(
        store.card(&ids[1]).unwrap().engine.interaction_mode,
        Some(ProviderInteractionMode::Plan)
    );
    host.shutdown().await;
}

#[tokio::test]
async fn merge_back_input_persists_metadata_and_keeps_stop_hold() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let id = ThreadId::new("merge-back-actor");
    let card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    store
        .create(
            &id,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: goat2_contracts::ThreadKind::User,
                title: "merge target".into(),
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
                follow_up_mode: FollowUpMode::Followup,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let options = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    let host = Host::open(
        options,
        store.clone(),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let actor = host.actor(&id).unwrap();
    let (reply, received) = oneshot::channel();
    actor
        .send(Msg::Stop {
            hold: true,
            fence: None,
            reply: Some(reply),
        })
        .unwrap();
    received.await.unwrap().unwrap();
    let source = MergeBackSource {
        thread_id: ThreadId::new("merge-source"),
        epoch: goat2_contracts::Epoch::new("123e4567-e89b-42d3-a456-426614174000"),
        seq: 42,
        run_id: None,
    };
    let hash = "a".repeat(64);
    let boundary = store.recovery_boundary(&id).unwrap();
    store
        .append(
            &id,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    archived_at: Some(Some("2026-11-29T00:00:00Z".into())),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
    let before = store.read_after(&id, 0).unwrap().len();
    let (reply, received) = oneshot::channel();
    actor
        .send(Msg::Input(
            NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text: "merged result".into(),
                attachments: vec![],
                context_records: vec![],
                mode: Some(InputMode::Followup),
                client_request_id: "archived-merge-input".into(),
                kind: Some(InputKind::MergeBack),
                source: Some(source.clone()),
                request_hash: Some(hash.clone()),
                target_boundary: Some(boundary.clone()),
                model_override: None,
                quoted_message: None,
                trigger: None,
            },
            reply,
        ))
        .unwrap();
    assert!(received.await.unwrap().is_err());
    assert_eq!(store.read_after(&id, 0).unwrap().len(), before);
    store
        .append(
            &id,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    archived_at: Some(None),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
    let (reply, received) = oneshot::channel();
    actor
        .send(Msg::Input(
            NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text: "merged result".into(),
                attachments: vec![],
                context_records: vec![],
                mode: Some(InputMode::Followup),
                client_request_id: "merge-input".into(),
                kind: Some(InputKind::MergeBack),
                source: Some(source.clone()),
                request_hash: Some(hash.clone()),
                target_boundary: Some(boundary),
                model_override: None,
                quoted_message: None,
                trigger: None,
            },
            reply,
        ))
        .unwrap();
    received.await.unwrap().unwrap();
    let lines = store.read_after(&id, 0).unwrap();
    let accepted = lines
        .iter()
        .find_map(|line| match &line.event {
            LogEvent::InputAccepted(input) if input.client_request_id == "merge-input" => {
                Some(input)
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(accepted.kind, Some(InputKind::MergeBack));
    assert_eq!(accepted.source, Some(source));
    assert_eq!(accepted.request_hash.as_deref(), Some(hash.as_str()));
    assert_eq!(accepted.from, InputSource::System);
    assert_eq!(accepted.mode, InputMode::Followup);
    assert!(!accepted.starts_run);
    assert_eq!(store.fold(&id).unwrap().queued_inputs.len(), 1);
    assert!(fake.turn_attempts().is_empty());

    let (reply, received) = oneshot::channel();
    actor
        .send(Msg::Input(
            NewInput {
                caller_run: None,
                from: InputSource::System,
                // An agent's ordinary send; a host wake (no author) never undoes a Stop.
                created_by: Some(goat2_contracts::Actor::Agent),
                sender_thread_id: None,
                creation_source: None,
                text: "normal send".into(),
                attachments: vec![],
                context_records: vec![],
                mode: Some(InputMode::Followup),
                client_request_id: "normal-input".into(),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
                quoted_message: None,
                trigger: None,
            },
            reply,
        ))
        .unwrap();
    received.await.unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !fake.turn_attempts().iter().any(|(thread, _)| thread == &id) {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("ordinary system input releases the Stop hold");
    host.shutdown().await;
}

#[tokio::test]
async fn fork_guard_cancellation_after_mailbox_insertion_releases_same_hold() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let source = goat2_contracts::EngineRef {
        driver: goat2_contracts::EngineDriver::Codex,
        id: "source".into(),
    };
    let task = tokio::spawn(acquire_fork_head(tx, source, 7));
    let (id, reply) = match rx.recv().await.unwrap() {
        Msg::AcquireForkHead {
            id,
            expected_seq,
            reply,
            ..
        } => {
            assert_eq!(expected_seq, 7);
            (id, reply)
        }
        other => panic!("expected acquire, got {other:?}"),
    };
    let mut holds = std::collections::HashSet::new();
    assert!(holds.insert(id.clone()));
    task.abort();
    assert!(task.await.err().unwrap().is_cancelled());
    assert!(reply.send(Ok(())).is_err());
    match rx.recv().await.unwrap() {
        Msg::ReleaseForkHead { id: released } => {
            assert_eq!(released, id);
            assert!(holds.remove(&released));
        }
        other => panic!("expected release, got {other:?}"),
    }
    assert!(holds.is_empty());
}

#[tokio::test]
async fn fork_head_failed_reply_releases_real_actor_hold() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let source = ThreadId::new("fork-failed-reply-source");
    let card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    let engine_ref = goat2_contracts::EngineRef {
        driver: goat2_contracts::EngineDriver::Codex,
        id: "fork-failed-reply-native".into(),
    };
    store
        .create(
            &source,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: goat2_contracts::ThreadKind::User,
                title: "source".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: Some(engine_ref),
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card.engine,
                follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let options = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    let host = Host::open(
        options,
        store,
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let actor = host.actor(&source).unwrap();
    let expected_engine_ref = host.store().card(&source).unwrap().engine_ref.unwrap();
    let expected_seq = host.store().last_seq(&source).unwrap();

    // Establish that these exact source values pass the actor's acquisition checks.
    let (reply, received) = oneshot::channel();
    actor
        .send(Msg::AcquireForkHead {
            id: "control-hold".into(),
            expected_engine_ref: expected_engine_ref.clone(),
            expected_seq,
            reply,
        })
        .unwrap();
    received.await.unwrap().unwrap();
    actor
        .send(Msg::ReleaseForkHead {
            id: "control-hold".into(),
        })
        .unwrap();

    let (reply, received) = oneshot::channel();
    drop(received);
    actor
        .send(Msg::AcquireForkHead {
            id: "failed-reply-hold".into(),
            expected_engine_ref,
            expected_seq,
            reply,
        })
        .unwrap();
    host.command(goat2_contracts::ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "fork-failed-reply-req".into(),
        client_request_id: "fork-failed-reply-input".into(),
        thread_id: source.clone(),
        text: "start after failed reply".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !fake.turn_attempts().iter().any(|(id, _)| id == &source) {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("source must start after failed acquisition reply");
    host.shutdown().await;
}
