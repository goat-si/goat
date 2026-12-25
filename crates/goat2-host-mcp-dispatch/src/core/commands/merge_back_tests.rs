//! The merge-back command tests of goat2-host-core's core::commands: one case runs McpHost::thread_merge_back
//! on a whole Host, so the family moved up with the MCP effects.

use super::*;
use crate::HostMcp as _;
use crate::api::Command;
use crate::core::Host;
use crate::core::actor::Msg;
use goat2_contracts::ThreadId;

#[tokio::test]
async fn simultaneous_merge_requests_join_or_conflict() {
    Box::pin(merge_test("join")).await;
}

#[tokio::test]
async fn merge_caller_cancellation_preserves_acceptance() {
    Box::pin(merge_test("cancel")).await;
}

#[tokio::test]
async fn merge_settlement_failure_remains_unknown() {
    Box::pin(merge_test("settlement")).await;
}

#[tokio::test]
async fn merge_shutdown_aborts_paused_preparation() {
    Box::pin(merge_test("shutdown")).await;
}

#[tokio::test]
async fn merge_back_shutdown_bounded_admitting_reconciles_after_restart() {
    Box::pin(merge_test("bounded")).await;
}

#[tokio::test]
async fn merge_back_caller_ends_after_admission_releases_receipt() {
    Box::pin(merge_test("fence-ended")).await;
}

#[tokio::test]
async fn merge_back_stopping_caller_releases_receipt() {
    Box::pin(merge_test("fence-stopping")).await;
}

#[tokio::test]
async fn merge_back_replaced_caller_releases_receipt() {
    Box::pin(merge_test("fence-replaced")).await;
}

#[tokio::test]
async fn merge_back_concurrent_caller_ending_releases_receipt() {
    Box::pin(merge_test("fence-concurrent")).await;
}

#[tokio::test]
async fn merge_back_ended_caller_receipt_absent_after_restart() {
    Box::pin(merge_test("fence-restart")).await;
}

#[tokio::test]
async fn merge_back_self_caller_ends_before_actor_step() {
    Box::pin(merge_test("fence-self")).await;
}

#[tokio::test]
async fn merge_back_late_turn_started_keeps_stop_fence() {
    Box::pin(merge_test("fence-late-start")).await;
}

/// Bounds a wait in [merge_test] so a regression (the merge failing before it reaches the
/// test pause, or a Stop reply that never comes) fails the test instead of hanging it.
async fn merge_wait<T>(what: &str, wait: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(std::time::Duration::from_secs(60), wait)
        .await
        .unwrap_or_else(|_| panic!("merge_test: {what} did not happen within 60 s"))
}

async fn merge_test(case: &str) {
    use crate::api::{McpHost, SurfaceResult, WsHost};
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};
    use goat2_contracts::{
        FollowUpMode, ForkedFrom, InputKind, LogEvent, RunFinished, RunOutcome, RunStarted,
        ThreadCreated, ThreadKind,
    };
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let example: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    let target = ThreadId::new("concurrent-merge-target");
    let source = ThreadId::new("concurrent-merge-source");
    let caller_id = if case == "fence-self" {
        target.clone()
    } else {
        ThreadId::new("concurrent-merge-caller")
    };
    let created = |forked_from| ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: "merge".into(),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: None,
        forked_from,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: example.engine.clone(),
        follow_up_mode: FollowUpMode::Followup,
        bot_work_kind: None,
        google_workspace_connectors: None,
    };
    if case.starts_with("fence-") && case != "fence-self" {
        store.create(&caller_id, created(None)).unwrap();
    }
    let parent = (case == "fence-late-start").then(|| goat2_contracts::ParentRef {
        thread_id: caller_id.clone(),
        by_item_id: "item".into(),
        wake_policy: Default::default(),
    });
    let mut target_created = created(None);
    target_created.parent = parent.clone();
    store.create(&target, target_created).unwrap();
    let card = store.card(&target).unwrap();
    let mut source_created = created(Some(ForkedFrom {
        thread_id: target.clone(),
        epoch: Some(card.epoch),
        seq: card.applied_seq,
        run_id: None,
    }));
    source_created.parent = parent;
    store.create(&source, source_created).unwrap();
    store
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
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        store.clone(),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let key = format!("merge-test-{case}");
    let frame = |run: Option<&str>| -> Command {
        let mut value = serde_json::json!({
            "type": "merge_back", "reqId": "r", "clientRequestId": &key,
            "threadId": source, "targetThreadId": target,
        });
        if let Some(run) = run {
            value["runId"] = run.into();
        }
        serde_json::from_value(value).unwrap()
    };
    if case == "fence-late-start" {
        return Box::pin(async {
                fake.hold_turn_started(&caller_id, true);
            fake.hold_interrupts(true);
            let start = serde_json::from_value(serde_json::json!({
                "type":"send_input", "reqId":"r", "clientRequestId":"late-start-input",
                "threadId":caller_id, "text":"work", "mode":"followup"
            }))
            .unwrap();
            host.command(start).await.unwrap();
            let grant = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    let token = fake.calls().into_iter().find_map(|call| match call {
                        FakeCall::Start {
                            thread_id,
                            mcp_token,
                            ..
                        } if thread_id == caller_id => Some(mcp_token),
                        _ => None,
                    });
                    if fake.active_turn(&caller_id).is_some()
                        && matches!(
                            host.start_gate_probe(&caller_id),
                            Some((crate::core::GateState::Waiting, _))
                        )
                        && let Some(grant) = token.as_deref().and_then(|token| host.mcp().grant(token))
                    {
                        break grant;
                    }
                    // discipline-allow: test-fixed-sleep moved unchanged from core/commands.rs
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("turn and waiting gate");
            let (tx, rx) = tokio::sync::oneshot::channel();
            assert!(host.send(
                &caller_id,
                Msg::Stop {
                    hold: true,
                    fence: None,
                    reply: Some(tx)
                }
            ));
            tokio::time::timeout(std::time::Duration::from_secs(10), rx)
                .await
                .expect("Stop reply")
                .unwrap()
                .unwrap();
            assert!(host.runtime_of(&caller_id).unwrap().stopping);
            fake.hold_turn_started(&caller_id, false);
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                while !matches!(
                    host.start_gate_probe(&caller_id),
                    Some((crate::core::GateState::Bound, _))
                ) {
                    // discipline-allow: test-fixed-sleep moved unchanged from core/commands.rs
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("late TurnStarted bound");
            assert!(host.runtime_of(&caller_id).unwrap().stopping);
            let caller = host.mcp().caller(&grant).await.unwrap();
            let args = crate::api::ThreadMergeBackArgs {
                source_thread_id: Some(source.clone()),
                target_thread_id: target.clone(),
                source_point: crate::api::MergeBackSourcePoint::Run {
                    run_id: "finished".into(),
                },
                client_request_id: key.clone(),
            };
            host.mcp().authorize_thread_merge_back(&caller, &args)
                .await
                .unwrap();
            match tokio::time::timeout(
                std::time::Duration::from_secs(10),
                host.mcp().thread_merge_back(&caller, args),
            )
            .await
            .expect("merge reply")
            {
                SurfaceResult::Error { error } => assert_eq!(error.reason, "no_active_run"),
                other => panic!("stopping caller must be refused: {other:?}"),
            }
            assert_eq!(store.read_after(&target, 0).unwrap().iter().filter(|line| matches!(
                &line.event, LogEvent::InputAccepted(input) if input.kind == Some(InputKind::MergeBack)
            )).count(), 0);
            let count: i64 = host
                .keys()
                .durable()
                .unwrap()
                .with_db(|db| {
                    db.query_row("SELECT count(*) FROM merge_back_receipts", [], |row| {
                        row.get(0)
                    })
                })
                .unwrap();
            assert_eq!(count, 0, "no admitting or rejected receipt remains");
            assert_eq!(fake.release_interrupts(&caller_id), 1);
            host.shutdown().await;
            })
            .await;
    }
    if case.starts_with("fence-") {
        return Box::pin(async {
            async fn active(host: &Host, id: &ThreadId) -> CallerRun {
                tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    loop {
                        if let Some(rt) = host.runtime_of(id)
                            && let Some(run_id) = rt.active_run
                        {
                            return CallerRun {
                                thread_id: id.clone(),
                                run_id,
                                process_generation: rt.process_generation,
                            };
                        }
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("caller run did not start")
            }
            let send = |key: &str| {
                serde_json::from_value(serde_json::json!({
                    "type":"send_input", "reqId":"r", "clientRequestId":key,
                    "threadId":caller_id, "text":"work", "mode":"followup"
                }))
                .unwrap()
            };
            host.command(send("fence-start")).await.unwrap();
            let caller = active(&host, &caller_id).await;
            let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = tokio::sync::oneshot::channel();
            MERGE_TEST_ADMIT_PAUSE.lock().unwrap().insert(
                key.clone(),
                MergeTestPause {
                    entered: entered_tx,
                    release: release_rx,
                },
            );
            let first_host = host.clone();
            let first_caller = caller.clone();
            let first_frame = frame(Some("finished"));
            let first = tokio::spawn(async move {
                handle_merge_back_for(&first_host, first_frame, Some(first_caller)).await
            });
            merge_wait("the merge-back reaching the admit pause", entered_rx)
                .await
                .unwrap();
            let mut concurrent = if case == "fence-concurrent" {
                Some(Box::pin(handle_merge_back_for(
                    &host,
                    frame(Some("finished")),
                    Some(caller.clone()),
                )))
            } else {
                None
            };
            if let Some(second) = concurrent.as_mut() {
                assert!(futures_util::poll!(second.as_mut()).is_pending());
            }
            if case == "fence-stopping" {
                fake.hold_interrupts(true);
                let (tx, rx) = tokio::sync::oneshot::channel();
                assert!(host.send(
                    &caller_id,
                    Msg::Stop {
                        hold: true,
                        fence: None,
                        reply: Some(tx)
                    }
                ));
                merge_wait("the Stop reply", rx).await.unwrap().unwrap();
                assert!(host.runtime_of(&caller_id).unwrap().stopping);
            } else {
                assert!(fake.finish_turn(&caller_id, "done"));
                tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    while host.runtime_of(&caller_id).unwrap().active_run.is_some() {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("caller run did not end");
            }
            if case == "fence-replaced" {
                host.command(send("fence-replacement")).await.unwrap();
                assert_ne!(active(&host, &caller_id).await.run_id, caller.run_id);
            }
            release_tx.send(()).unwrap();
            assert_eq!(first.await.unwrap().unwrap_err().reason, "no_active_run");
            if let Some(second) = concurrent {
                assert_eq!(second.await.unwrap_err().reason, "no_active_run");
            }
            let count_receipts = || {
                host.keys()
                    .durable()
                    .unwrap()
                    .with_db(|db| {
                        db.query_row(
                            "SELECT count(*) FROM merge_back_receipts WHERE key = ?1",
                            [crate::mcp::key_domains::merge_back::key(&key)],
                            |row| row.get::<_, i64>(0),
                        )
                    })
                    .unwrap()
            };
            assert_eq!(count_receipts(), 0);
            assert_eq!(store.read_after(&target, 0).unwrap().iter().filter(|line| matches!(
                &line.event, LogEvent::InputAccepted(input) if input.kind == Some(InputKind::MergeBack)
            )).count(), 0);
            if case == "fence-restart" {
                host.shutdown().await;
                let reopened = Host::open(
                    HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
                    store.clone(),
                    Arc::new(FakeEngine::new(FakeScript::default())),
                    StallRecorder::open(dir.path()).unwrap(),
                )
                .unwrap();
                reopened.start(&[]).await.unwrap();
                let count: i64 = reopened
                    .keys()
                    .durable()
                    .unwrap()
                    .with_db(|db| {
                        db.query_row(
                            "SELECT count(*) FROM merge_back_receipts WHERE key = ?1",
                            [crate::mcp::key_domains::merge_back::key(&key)],
                            |row| row.get(0),
                        )
                    })
                    .unwrap();
                assert_eq!(count, 0);
                reopened.shutdown().await;
                return;
            }
            if case == "fence-stopping" {
                assert_eq!(fake.release_interrupts(&caller_id), 1);
                tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    while host.runtime_of(&caller_id).unwrap().active_run.is_some() {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .unwrap();
            }
            if case != "fence-replaced" {
                host.command(send("fence-retry-start")).await.unwrap();
            }
            let next = active(&host, &caller_id).await;
            assert_ne!(next.run_id, caller.run_id);
            let accepted =
                handle_merge_back_for(&host, frame(Some("finished")), Some(next.clone()))
                    .await
                    .unwrap();
            let replay = handle_merge_back_for(&host, frame(Some("finished")), Some(next))
                .await
                .unwrap();
            assert_eq!(accepted.input_id, replay.input_id);
            assert_eq!(store.read_after(&target, 0).unwrap().iter().filter(|line| matches!(
                &line.event, LogEvent::InputAccepted(input) if input.kind == Some(InputKind::MergeBack)
            )).count(), 1);
            host.shutdown().await;
            })
            .await;
    }
    if case == "settlement" {
        MERGE_TEST_FAIL_SETTLEMENT
            .lock()
            .unwrap()
            .insert(key.clone());
        assert_eq!(
            host.command(frame(Some("finished")))
                .await
                .unwrap_err()
                .reason,
            "unknown_outcome"
        );
        let keys = host.keys();
        let durable = keys.durable().unwrap();
        let state: String = durable
            .with_db(|db| {
                db.query_row(
                    "SELECT state FROM merge_back_receipts WHERE key = ?1",
                    [crate::mcp::key_domains::merge_back::key(&key)],
                    |row| row.get(0),
                )
            })
            .unwrap();
        assert_eq!(state, "admitting");
        assert_eq!(
            host.command(frame(Some("finished")))
                .await
                .unwrap_err()
                .reason,
            "unknown_outcome"
        );
        assert_eq!(
            host.command(frame(None)).await.unwrap_err().reason,
            "idempotency_conflict"
        );
    } else {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let pauses = if case == "bounded" {
            &MERGE_TEST_ADMIT_PAUSE
        } else {
            &MERGE_TEST_PAUSE
        };
        pauses.lock().unwrap().insert(
            key.clone(),
            MergeTestPause {
                entered: entered_tx,
                release: release_rx,
            },
        );
        let first_host = host.clone();
        let first_frame = frame(Some("finished"));
        let first = tokio::spawn(async move { first_host.command(first_frame).await });
        merge_wait("the merge-back reaching the test pause", entered_rx)
            .await
            .unwrap();
        if case == "bounded" {
            // An admitted start that never settles consumes the engine shutdown budget.
            host.admit_start().unwrap();
            tokio::time::pause();
            let phase_start = tokio::time::Instant::now();
            let shutting_host = host.clone();
            let mut shutdown = tokio::spawn(async move { shutting_host.shutdown().await });
            tokio::task::yield_now().await;
            assert!(!shutdown.is_finished());
            tokio::time::advance(std::time::Duration::from_secs(2)).await;
            let _ = tokio::time::timeout(std::time::Duration::from_millis(10), first)
                .await
                .expect("merge was not aborted at the shutdown bound")
                .unwrap();
            tokio::time::advance(
                crate::core::ENGINE_SHUTDOWN_BUDGET.saturating_sub(phase_start.elapsed()),
            )
            .await;
            // Tokio timers expire on the next millisecond tick.
            tokio::time::advance(std::time::Duration::from_millis(1)).await;
            for _ in 0..100 {
                if host.starting_table().lock().unwrap().is_empty() {
                    break;
                }
                tokio::task::yield_now().await;
            }
            assert!(
                host.starting_table().lock().unwrap().is_empty(),
                "engine phase exceeded its shared deadline: {:?}",
                phase_start.elapsed()
            );
            assert!(
                phase_start.elapsed()
                    <= crate::core::ENGINE_SHUTDOWN_BUDGET + std::time::Duration::from_millis(1)
            );
            (&mut shutdown).await.unwrap();
            drop(release_tx);
            let reopened = Host::open(
                HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
                store.clone(),
                Arc::new(FakeEngine::new(FakeScript::default())),
                StallRecorder::open(dir.path()).unwrap(),
            )
            .unwrap();
            reopened.start(&[]).await.unwrap();
            let retry = reopened.command(frame(Some("finished"))).await.unwrap();
            let replay = reopened.command(frame(Some("finished"))).await.unwrap();
            assert_eq!(retry.input_id, replay.input_id);
            assert_eq!(replay.deduped, Some(true));
            assert_eq!(store.read_after(&target, 0).unwrap().iter().filter(|line| matches!(
                    &line.event, LogEvent::InputAccepted(input) if input.kind == Some(InputKind::MergeBack)
                )).count(), 1);
            reopened.shutdown().await;
            return;
        } else if case == "shutdown" {
            host.shutdown().await;
            let _ = release_tx.send(());
            let _ = first.await;
            assert_eq!(store.read_after(&target, 0).unwrap().iter().filter(|line| matches!(
                    &line.event, LogEvent::InputAccepted(input) if input.kind == Some(InputKind::MergeBack)
                )).count(), 0);
            let keys = host.keys();
            let count: i64 = keys
                .durable()
                .unwrap()
                .with_db(|db| {
                    db.query_row(
                        "SELECT count(*) FROM merge_back_receipts WHERE key = ?1",
                        [crate::mcp::key_domains::merge_back::key(&key)],
                        |row| row.get(0),
                    )
                })
                .unwrap();
            assert_eq!(count, 0);
            return;
        } else if case == "cancel" {
            first.abort();
            assert!(first.await.unwrap_err().is_cancelled());
            release_tx.send(()).unwrap();
            let retry = host.command(frame(Some("finished"))).await.unwrap();
            let replay = host.command(frame(Some("finished"))).await.unwrap();
            assert_eq!(retry.input_id, replay.input_id);
            assert!(retry.input_id.is_some());
            assert_eq!(replay.deduped, Some(true));
            let accepted = store
                .read_after(&target, 0)
                .unwrap()
                .into_iter()
                .find_map(|line| {
                    if let LogEvent::InputAccepted(input) = line.event
                        && input.kind == Some(InputKind::MergeBack)
                    {
                        Some(input.input_id)
                    } else {
                        None
                    }
                })
                .unwrap();
            assert_eq!(retry.input_id, Some(accepted));
            let keys = host.keys();
            let state: String = keys
                .durable()
                .unwrap()
                .with_db(|db| {
                    db.query_row(
                        "SELECT state FROM merge_back_receipts WHERE key = ?1",
                        [crate::mcp::key_domains::merge_back::key(&key)],
                        |row| row.get(0),
                    )
                })
                .unwrap();
            assert_eq!(state, "accepted");
        } else {
            let retry = host.command(frame(Some("finished")));
            tokio::pin!(retry);
            assert!(futures_util::poll!(retry.as_mut()).is_pending());
            assert_eq!(
                host.command(frame(None)).await.unwrap_err().reason,
                "idempotency_conflict"
            );
            release_tx.send(()).unwrap();
            let first = first.await.unwrap().unwrap();
            let retry = retry.await.unwrap();
            assert_eq!(first.input_id, retry.input_id);
            assert_eq!(retry.deduped, Some(true));
        }
    }
    assert_eq!(store.read_after(&target, 0).unwrap().iter().filter(|line| matches!(
            &line.event, LogEvent::InputAccepted(input) if input.kind == Some(InputKind::MergeBack)
        )).count(), 1);
    host.shutdown().await;
}
