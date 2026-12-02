//! Explicit 9-variant `ActorPhase` FSM invariant tests (`T1`–`T6`, `T10`).

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    EngineDriver, EngineRef, FollowUpMode, InputAccepted, InputId, InputMode, InputSource,
    LogEvent, ModelSelection, ProviderInstanceId, QueuedInput, RequestId, RequestKind,
    RequestOutcome, RunId, RunOutcome, RunStarted, StoppedBy, ThreadCard, ThreadCreated, ThreadId,
    ThreadKind,
};
use tokio::sync::{mpsc, oneshot};

use super::super::Actor;
use super::super::msg::{Msg, NewInput, QueueEdit, Resolution};
use super::super::phase::{
    ActorPhase, FencedState, ForkState, QueueState, RunSteers, RunningState, SessionState,
    SettleState, StartingProcessState, StartingTurnState, StoppingState, TUI_WAITS_FOR_WORK,
    TuiState, WaitingPermitState,
};
use crate::api::{InterruptStatus, Reason};
use crate::core::commands::CallerRun;
use crate::core::sched::Priority;
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
use crate::engine::{EngineEvent, TurnOutcome, TurnStartResult};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};
use crate::thread_actions::OrganizeOp;

struct TestEnv {
    _dir: tempfile::TempDir,
    work_dir: std::path::PathBuf,
    host: Host,
    fake: FakeEngine,
    id: ThreadId,
    actor: Actor,
    _rx: mpsc::UnboundedReceiver<Msg>,
}

fn fixture_card() -> ThreadCard {
    serde_json::from_str(include_str!(
        "../../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap()
}

fn new_env(thread_name: &str, max_runs: usize, script: FakeScript) -> TestEnv {
    let dir = tempfile::tempdir().unwrap();
    let work_dir = dir.path().join("workspace");
    std::fs::create_dir_all(&work_dir).unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let mut card = fixture_card();
    card.engine.cwd = work_dir.to_string_lossy().into_owned();
    let id = ThreadId::new(thread_name);
    let engine_ref = EngineRef {
        driver: EngineDriver::Codex,
        id: format!("native-{thread_name}"),
    };
    store
        .create(
            &id,
            ThreadCreated {
                kind: ThreadKind::User,
                title: thread_name.to_owned(),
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
                follow_up_mode: FollowUpMode::Followup,
            },
        )
        .unwrap();
    let fake = FakeEngine::new(script);
    let mut options = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "token".into(),
        work_dir.to_string_lossy().into_owned(),
    );
    options.max_runs = Some(max_runs);
    let host = Host::open(
        options,
        store,
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let (tx, rx) = mpsc::unbounded_channel();
    let actor = Actor {
        host: host.clone(),
        id: id.clone(),
        parent: None,
        phase: ActorPhase::Idle,
        queue: QueueState::default(),
        session: SessionState::default(),
        tui: TuiState::default(),
        fork: ForkState::default(),
        settle: SettleState::default(),
        tx,
    };
    TestEnv {
        _dir: dir,
        work_dir,
        host,
        fake,
        id,
        actor,
        _rx: rx,
    }
}

fn user_input(client_request_id: &str, text: &str, mode: InputMode) -> NewInput {
    NewInput {
        caller_run: None,
        from: InputSource::User,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text: text.to_owned(),
        attachments: Vec::new(),
        mode: Some(mode),
        client_request_id: client_request_id.to_owned(),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
    }
}

fn append_queued_input(env: &TestEnv, input_id: &str, text: &str) -> InputId {
    let id = InputId::new(input_id);
    env.host
        .append(
            &env.id,
            vec![LogEvent::InputAccepted(InputAccepted {
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                input_id: id.clone(),
                from: InputSource::User,
                mode: InputMode::Followup,
                text: text.to_owned(),
                attachments: Vec::new(),
                client_request_id: format!("req-{input_id}"),
                kind: None,
                source: None,
                request_hash: None,
                starts_run: false,
            })],
        )
        .unwrap();
    id
}

/// T1 (H1): `ActorPhase::Preparing` is distinct from `Idle`, reports `is_busy() == true`, and
/// blocks `OpenTui`, `SwitchProvider`, `AcquireForkHead`, `StartQueued`, `StopIdleForWorkspace`,
/// and `RestartIfStale`.
#[tokio::test]
async fn preparing_blocks_open_tui_switch_provider_fork_head_and_start_queued() {
    let mut env = new_env("t1-preparing", 1, FakeScript::default());
    let queued_id = append_queued_input(&env, "in-prep-1", "queued during prep");
    env.actor.queue.held = true;
    env.actor.phase = ActorPhase::Preparing;

    assert!(env.actor.phase.is_busy());
    assert!(!env.actor.phase.is_idle());
    env.actor.sync_runtime();
    assert!(env.host.runtime_of(&env.id).unwrap().busy);

    // 1. OpenTui rejected while Preparing
    let (reply, rx) = oneshot::channel();
    env.actor.handle(Msg::OpenTui((80, 24), reply)).await;
    let err = rx.await.unwrap().unwrap_err();
    assert_eq!(err.code, Reason::NotAllowed);
    assert_eq!(err.message, TUI_WAITS_FOR_WORK);

    // 2. SwitchProvider rejected while Preparing (even targeting another instance)
    let (reply, rx) = oneshot::channel();
    env.actor
        .handle(Msg::SwitchProvider {
            selection: ModelSelection {
                instance_id: ProviderInstanceId::new("other-provider"),
                model: "other-model".into(),
                options: None,
            },
            defer_if_busy: false,
            runtime_mode: None,
            follow_up_mode: None,
            reply,
        })
        .await;
    let err = rx.await.unwrap().unwrap_err();
    assert_eq!(err.code, Reason::ThreadRunning);

    // 3. AcquireForkHead rejected while Preparing
    let card = env.host.inner.store.card(&env.id).unwrap();
    let seq = env.host.inner.store.last_seq(&env.id).unwrap();
    let (reply, rx) = oneshot::channel();
    env.actor
        .handle(Msg::AcquireForkHead {
            id: "hold-1".into(),
            expected_engine_ref: card.engine_ref.unwrap(),
            expected_seq: seq,
            reply,
        })
        .await;
    let err = rx.await.unwrap().unwrap_err();
    assert_eq!(err.code, Reason::NotAvailable);

    // 4. StartQueued rejected while Preparing
    let (reply, rx) = oneshot::channel();
    env.actor.handle(Msg::StartQueued(queued_id, reply)).await;
    let err = rx.await.unwrap().unwrap_err();
    assert_eq!(err.code, Reason::ThreadRunning);

    // 5. StopIdleForWorkspace rejected while Preparing
    let (reply, rx) = oneshot::channel();
    env.actor.handle(Msg::StopIdleForWorkspace(reply)).await;
    let err = rx.await.unwrap().unwrap_err();
    assert_eq!(err.code, Reason::NotAllowed);

    // 6. RestartIfStale skips Preparing (returns Ok(false))
    let (reply, rx) = oneshot::channel();
    env.actor.handle(Msg::RestartIfStale(reply)).await;
    assert!(!rx.await.unwrap().unwrap());
}

/// T2 (H2): Fencing while `WaitingPermit` drops `PermitWaitGuard` (aborting the waiter task),
/// withdraws the thread from `sched`, synchronously refuses `rt.start_gate` / marks `rt.fenced`,
/// answers a pending `queued_start` reply, and enters terminal `ActorPhase::Fenced`.
#[tokio::test]
async fn fenced_during_waiting_permit_aborts_waiter_withdraws_sched_and_answers_queued_start() {
    let mut env = new_env("t2-fence-wait", 1, FakeScript::default());
    let _input = append_queued_input(&env, "in-wait-1", "wait for slot");

    // Saturate the single run slot so `maybe_start()` spawns a background waiter task.
    let blocker = env.host.inner.sched.acquire(Priority::Human).await.unwrap();

    let (start_reply_tx, start_reply_rx) = oneshot::channel();
    env.actor.queue.start_reply = Some(start_reply_tx);
    env.actor.maybe_start();
    assert!(matches!(
        env.actor.phase,
        ActorPhase::WaitingPermit(WaitingPermitState {
            admitted: false,
            wait: Some(_),
        })
    ));

    // Trip the fence synchronously (no `.await` yet).
    env.actor.trip_fence();

    assert!(matches!(
        env.actor.phase,
        ActorPhase::Fenced(FencedState {
            interrupted_run: None,
            needs_settle: true,
        })
    ));
    // Queued start reply was answered synchronously.
    assert_eq!(start_reply_rx.await.unwrap(), Ok(None));
    // Runtime snapshot already reflects the fence synchronously.
    assert!(env.host.runtime_of(&env.id).unwrap().fenced.is_some());

    // Releasing the blocker slot must NOT deliver a permit to the fenced actor (withdrawn from
    // sched and waiter task aborted), and a fresh acquire succeeds immediately.
    drop(blocker);
    tokio::task::yield_now().await;
    let next = tokio::time::timeout(
        Duration::from_secs(2),
        env.host.inner.sched.acquire(Priority::Human),
    )
    .await
    .expect("fenced waiter must not steal the released run slot")
    .unwrap();
    drop(next);
    assert!(
        env._rx.try_recv().is_err(),
        "aborted permit waiter must not send Msg::Permit after fence"
    );
}

/// T3 (H3): `admitted` exists only on `WaitingPermit` and `StartingProcess`, so a previously
/// admitted start attempt can never leak `admitted = true` into a subsequent un-admitted attempt.
#[tokio::test]
async fn start_admitted_does_not_leak_from_previous_attempt() {
    let mut env = new_env("t3-admitted-leak", 1, FakeScript::default());
    let _input = append_queued_input(&env, "in-adm-1", "first attempt");

    // Attempt 1: slot is free -> enters `WaitingPermit { admitted: true }`.
    env.actor.maybe_start();
    assert!(env.actor.phase.is_admitted_start());
    assert!(matches!(
        env.actor.phase,
        ActorPhase::WaitingPermit(WaitingPermitState { admitted: true, .. })
    ));
    // Drain the Msg::Permit that attempt 1 queued, then stop attempt 1 back to Idle.
    let permit_msg = env._rx.try_recv().expect("attempt 1 queued Msg::Permit");
    env.actor.stop(true).await;
    assert!(env.actor.phase.is_idle());
    assert!(!env.actor.phase.is_admitted_start());
    drop(permit_msg);

    // Attempt 2: hold the only run slot so the next attempt must wait.
    let blocker = env.host.inner.sched.acquire(Priority::Human).await.unwrap();
    env.actor.set_held(false);
    env.actor.maybe_start();

    assert!(matches!(
        env.actor.phase,
        ActorPhase::WaitingPermit(WaitingPermitState {
            admitted: false,
            wait: Some(_),
        })
    ));
    assert!(!env.actor.phase.is_admitted_start());
    assert!(
        !env.actor
            .admits_start(&InputSource::User, &InputMode::Followup, false),
        "new input must not inherit admitted=true from attempt 1"
    );

    // Clean up waiter and slot.
    env.actor.stop(true).await;
    drop(blocker);
}

/// T4 (H4): `workspace_hold` is RAII-owned exclusively by active phases (`StartingProcess`,
/// `StartingTurn`, `Running`, `Stopping`) and released immediately on every transition to a
/// non-active phase (`Idle`, `Fenced`, `Deleted`).
#[tokio::test]
async fn workspace_hold_released_on_every_non_active_transition() {
    let mut env = new_env("t4-workspace-hold", 4, FakeScript::default());
    let path = env.work_dir.clone();

    // 1. StartingProcess -> Idle via stop(true)
    let permit = env.host.inner.sched.acquire(Priority::Human).await.unwrap();
    let hold = crate::worktree::lease::try_share(&path).unwrap();
    env.actor.phase = ActorPhase::StartingProcess(StartingProcessState {
        permit,
        workspace_hold: hold,
        admitted: true,
        pgen: 1,
    });
    assert!(env.actor.phase.has_workspace_hold());
    assert!(crate::worktree::lease::try_lease(&path).is_none());
    env.actor.stop(true).await;
    assert!(env.actor.phase.is_idle());
    assert!(!env.actor.phase.has_workspace_hold());
    drop(
        crate::worktree::lease::try_lease(&path)
            .expect("StartingProcess -> Idle must release workspace_hold"),
    );

    // 2. Running -> Idle via finish_run
    let permit = env.host.inner.sched.acquire(Priority::Human).await.unwrap();
    let hold = crate::worktree::lease::try_share(&path).unwrap();
    let run_id = RunId::new("run-hold-finish");
    env.host
        .append(
            &env.id,
            vec![LogEvent::RunStarted(RunStarted {
                run_id: run_id.clone(),
                input_ids: Vec::new(),
                generation: 1,
                engine_ref: None,
            })],
        )
        .unwrap();
    env.actor.phase = ActorPhase::Running(RunningState {
        run_id,
        turn_id: Some("turn-hold-1".into()),
        permit,
        workspace_hold: hold,
        engine_requests: Vec::new(),
        steered: Vec::new(),
        steers: RunSteers::default(),
        signins: Vec::new(),
        usage: None,
    });
    assert!(env.actor.phase.has_workspace_hold());
    assert!(crate::worktree::lease::try_lease(&path).is_none());
    env.actor.finish_run(RunOutcome::Completed, None).await;
    assert!(env.actor.phase.is_idle());
    assert!(!env.actor.phase.has_workspace_hold());
    drop(
        crate::worktree::lease::try_lease(&path)
            .expect("Running -> Idle must release workspace_hold"),
    );

    // 3. StartingTurn -> Fenced via trip_fence()
    let permit = env.host.inner.sched.acquire(Priority::Human).await.unwrap();
    let hold = crate::worktree::lease::try_share(&path).unwrap();
    env.actor.phase = ActorPhase::StartingTurn(StartingTurnState {
        run_id: RunId::new("run-hold-fence"),
        permit,
        workspace_hold: hold,
        gated: false,
    });
    assert!(env.actor.phase.has_workspace_hold());
    assert!(crate::worktree::lease::try_lease(&path).is_none());
    env.actor.trip_fence();
    assert!(env.actor.phase.is_fenced());
    assert!(!env.actor.phase.has_workspace_hold());
    drop(
        crate::worktree::lease::try_lease(&path)
            .expect("StartingTurn -> Fenced must release workspace_hold"),
    );

    // 4. Stopping -> Fenced via trip_fence() on a fresh actor
    let mut env2 = new_env("t4-workspace-hold-stopping", 4, FakeScript::default());
    let path2 = env2.work_dir.clone();
    let permit = env2
        .host
        .inner
        .sched
        .acquire(Priority::Human)
        .await
        .unwrap();
    let hold = crate::worktree::lease::try_share(&path2).unwrap();
    env2.actor.phase = ActorPhase::Stopping(StoppingState {
        run: RunningState {
            run_id: RunId::new("run-stopping-fence"),
            turn_id: Some("turn-stopping-1".into()),
            permit,
            workspace_hold: hold,
            engine_requests: Vec::new(),
            steered: Vec::new(),
            steers: RunSteers::default(),
            signins: Vec::new(),
            usage: None,
        },
        no_cascade: false,
        interrupted_by: None,
    });
    assert!(env2.actor.phase.has_workspace_hold());
    assert!(crate::worktree::lease::try_lease(&path2).is_none());
    env2.actor.trip_fence();
    assert!(env2.actor.phase.is_fenced());
    assert!(!env2.actor.phase.has_workspace_hold());
    drop(
        crate::worktree::lease::try_lease(&path2)
            .expect("Stopping -> Fenced must release workspace_hold"),
    );
}

/// T5 (H5): Once `Msg::Delete` transitions the actor to `ActorPhase::Deleted`, EVERY single
/// reply-bearing `Msg` variant receives `Err(Reason::ThreadNotFound)` instead of a dropped channel.
#[tokio::test]
async fn deleted_actor_replies_thread_not_found_to_all_request_variants() {
    let mut env = new_env("t5-deleted-all", 1, FakeScript::default());
    let (reply, rx) = oneshot::channel();
    env.actor.handle(Msg::Delete(reply)).await;
    rx.await.unwrap().unwrap();
    assert!(matches!(
        env.actor.phase,
        ActorPhase::Deleted { forgotten: false }
    ));

    macro_rules! assert_not_found {
        ($rx:expr, $label:expr) => {
            let err = $rx
                .await
                .expect(concat!(
                    $label,
                    ": reply channel must not be silently dropped"
                ))
                .unwrap_err();
            assert_eq!(err.code, Reason::ThreadNotFound, $label);
        };
    }

    // 1. AcquireForkHead
    let (reply, rx) = oneshot::channel();
    env.actor
        .handle(Msg::AcquireForkHead {
            id: "h".into(),
            expected_engine_ref: EngineRef {
                driver: EngineDriver::Codex,
                id: "n".into(),
            },
            expected_seq: 1,
            reply,
        })
        .await;
    assert_not_found!(rx, "AcquireForkHead");

    // 2. Input
    let (reply, rx) = oneshot::channel();
    env.actor
        .handle(Msg::Input(
            user_input("r1", "hi", InputMode::Followup),
            reply,
        ))
        .await;
    assert_not_found!(rx, "Input");

    // 3. Wake
    let (reply, rx) = oneshot::channel();
    env.actor
        .handle(Msg::Wake(
            user_input("r2", "wake", InputMode::Followup),
            reply,
        ))
        .await;
    assert_not_found!(rx, "Wake");

    // 4. OpenTui
    let (reply, rx) = oneshot::channel();
    env.actor.handle(Msg::OpenTui((80, 24), reply)).await;
    assert_not_found!(rx, "OpenTui");

    // 5. SwitchProvider
    let (reply, rx) = oneshot::channel();
    env.actor
        .handle(Msg::SwitchProvider {
            selection: ModelSelection {
                instance_id: ProviderInstanceId::new("p2"),
                model: "m2".into(),
                options: None,
            },
            defer_if_busy: false,
            runtime_mode: None,
            follow_up_mode: None,
            reply,
        })
        .await;
    assert_not_found!(rx, "SwitchProvider");

    // 6. StopIdleForWorkspace
    let (reply, rx) = oneshot::channel();
    env.actor.handle(Msg::StopIdleForWorkspace(reply)).await;
    assert_not_found!(rx, "StopIdleForWorkspace");

    // 7. Interrupt
    let (reply, rx) = oneshot::channel();
    env.actor
        .handle(Msg::Interrupt {
            run_id: None,
            hold: false,
            reason: None,
            stopped_by: None,
            reply,
        })
        .await;
    assert_not_found!(rx, "Interrupt");

    // 8. Stop { reply: Some }
    let (reply, rx) = oneshot::channel();
    env.actor
        .handle(Msg::Stop {
            hold: true,
            reply: Some(reply),
        })
        .await;
    assert_not_found!(rx, "Stop");

    // 9. ResumeQueue
    let (reply, rx) = oneshot::channel();
    env.actor.handle(Msg::ResumeQueue(reply)).await;
    assert_not_found!(rx, "ResumeQueue");

    // 10. StartQueued
    let (reply, rx) = oneshot::channel();
    env.actor
        .handle(Msg::StartQueued(InputId::new("in-1"), reply))
        .await;
    assert_not_found!(rx, "StartQueued");

    // 11. Resolve
    let (reply, rx) = oneshot::channel();
    env.actor
        .handle(Msg::Resolve(
            Resolution {
                request_id: RequestId::new("req-1"),
                outcome: RequestOutcome::Cancel,
                option_id: None,
                text: None,
                answers: None,
                answered_by: None,
            },
            reply,
        ))
        .await;
    assert_not_found!(rx, "Resolve");

    // 12. Queue
    let (reply, rx) = oneshot::channel();
    env.actor
        .handle(Msg::Queue(
            QueueEdit::Cancel {
                input_id: InputId::new("in-1"),
            },
            reply,
        ))
        .await;
    assert_not_found!(rx, "Queue");

    // 13. Organize
    let (reply, rx) = oneshot::channel();
    env.actor
        .handle(Msg::Organize(OrganizeOp::Unsettle, reply))
        .await;
    assert_not_found!(rx, "Organize");

    // 14. ArmSettleAfter
    let (reply, rx) = oneshot::channel();
    env.actor
        .handle(Msg::ArmSettleAfter {
            run_id: RunId::new("run-1"),
            reply,
        })
        .await;
    assert_not_found!(rx, "ArmSettleAfter");

    // 15. Delete (second delete)
    let (reply, rx) = oneshot::channel();
    env.actor.handle(Msg::Delete(reply)).await;
    assert_not_found!(rx, "Delete");

    // 16. RetryPreparation
    let (reply, rx) = oneshot::channel();
    env.actor.handle(Msg::RetryPreparation(reply)).await;
    assert_not_found!(rx, "RetryPreparation");

    // 17. RestartIfStale
    let (reply, rx) = oneshot::channel();
    env.actor.handle(Msg::RestartIfStale(reply)).await;
    assert_not_found!(rx, "RestartIfStale");

    // Forget transitions `forgotten` to true.
    env.actor.handle(Msg::Forget).await;
    assert!(matches!(
        env.actor.phase,
        ActorPhase::Deleted { forgotten: true }
    ));
}

/// T6 (H7): `ActorPhase::Stopping` preserves the first `InterruptedBy`, blocks steers and
/// `PromoteToSteer`, blocks self `caller_live`, and suppresses duplicate engine `interrupt()`
/// calls on subsequent `Interrupt` or `Stop` messages.
#[tokio::test]
async fn stopping_preserves_first_interrupted_by_and_blocks_steer_and_double_interrupt() {
    let script = FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    };
    let mut env = new_env("t6-stopping", 2, script);
    let _in1 = append_queued_input(&env, "in-run-1", "initial turn");

    // Drive the actor into `Running` with a real FakeEngine session.
    env.actor.maybe_start();
    let Msg::Permit(permit) = env._rx.recv().await.unwrap() else {
        panic!("expected Permit");
    };
    env.actor.on_permit(permit).await;
    let Msg::Started {
        pgen,
        start,
        result,
        usage_epoch,
        approval_guards,
    } = env._rx.recv().await.unwrap()
    else {
        panic!("expected Started");
    };
    env.actor
        .on_started(pgen, start, result, usage_epoch, approval_guards)
        .await;
    env.actor.session.pending_starts -= 1;
    env.actor.sync_runtime();

    let (run_id, turn_id) = match &env.actor.phase {
        ActorPhase::Running(run) => (run.run_id.clone(), run.turn_id.clone().unwrap()),
        _ => panic!("expected ActorPhase::Running"),
    };
    let self_caller = CallerRun {
        thread_id: env.id.clone(),
        run_id: run_id.clone(),
        process_generation: env.actor.session.pgen,
    };
    assert!(env.actor.caller_live(&self_caller));

    // Hold FakeEngine's interrupt finish so the turn stays in `Stopping` while we probe it.
    env.fake.hold_interrupts(true);

    // First interrupt -> transitions `Running` -> `Stopping`, records first `InterruptedBy`.
    let out1 = env
        .actor
        .interrupt(
            Some(run_id.clone()),
            false,
            Some("first reason".into()),
            Some(StoppedBy::Host),
        )
        .await;
    assert_eq!(out1.status, InterruptStatus::Interrupted);
    assert!(env.actor.phase.is_stopping());
    assert!(env.actor.phase.accepting_run().is_none());

    // 1. Self caller is now structurally rejected while Stopping.
    assert!(!env.actor.caller_live(&self_caller));

    // 2. Steer is structurally blocked while Stopping.
    let steer_q = QueuedInput {
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        input_id: append_queued_input(&env, "in-steer-1", "steer while stopping"),
        text: "steer while stopping".into(),
        mode: InputMode::Steer,
        source: InputSource::User,
        attachments: Vec::new(),
    };
    assert_eq!(env.actor.steer_now(&steer_q).await.unwrap(), None);
    assert!(
        !env.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Steer { .. })),
        "steer must never reach the engine while Stopping"
    );

    // 3. PromoteToSteer is structurally refused while Stopping.
    let err = env
        .actor
        .edit_queue(QueueEdit::PromoteToSteer {
            input_id: steer_q.input_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, Reason::SteerRefused);

    // 4. Second Interrupt must NOT send a second engine interrupt and must NOT overwrite the
    //    first `InterruptedBy`.
    let out2 = env
        .actor
        .interrupt(
            Some(run_id.clone()),
            true,
            Some("second reason".into()),
            Some(StoppedBy::Person),
        )
        .await;
    assert_eq!(out2.status, InterruptStatus::Interrupted);
    let interrupt_calls_after_double_interrupt = env
        .fake
        .calls()
        .into_iter()
        .filter(|c| matches!(c, FakeCall::Interrupt { .. }))
        .count();
    assert_eq!(
        interrupt_calls_after_double_interrupt, 1,
        "double interrupt while Stopping must not interrupt the engine twice"
    );

    // 5. A subsequent person Stop retries the engine interrupt (intended) but still preserves the
    //    first `InterruptedBy`.
    let stopped_id = env.actor.stop(true).await;
    assert_eq!(stopped_id, Some(run_id.clone()));
    let interrupt_calls_after_stop = env
        .fake
        .calls()
        .into_iter()
        .filter(|c| matches!(c, FakeCall::Interrupt { .. }))
        .count();
    assert_eq!(
        interrupt_calls_after_stop, 2,
        "person Stop while Stopping retries the engine interrupt while preserving InterruptedBy"
    );

    // Finish the turn as Interrupted -> RunFinished carries the FIRST InterruptedBy.
    env.actor
        .on_engine(EngineEvent::TurnFinished {
            turn_id,
            outcome: TurnOutcome::Interrupted,
        })
        .await;
    assert!(env.actor.phase.is_idle());
    let lines = env.host.inner.store.read_after(&env.id, 0).unwrap();
    let finished = lines
        .iter()
        .find_map(|l| match &l.event {
            LogEvent::RunFinished(f) if f.run_id == run_id => Some(f),
            _ => None,
        })
        .expect("RunFinished must be recorded");
    assert_eq!(finished.outcome, RunOutcome::Interrupted);
    assert_eq!(finished.reason.as_deref(), Some("first reason"));
    assert_eq!(finished.stopped_by, Some(StoppedBy::Host));
}

/// T10 (H6): `TurnStartResult::Unknown` settles directly from `ActorPhase::StartingTurn` via
/// `finish_run(RunOutcome::KnownUnknown)` without ever constructing a synthetic `Running` phase
/// with an empty `""` `turn_id` sentinel.
#[tokio::test]
async fn unknown_turn_start_settles_directly_without_synthetic_running_phase() {
    let script = FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    };
    let mut env = new_env("t10-unknown-start", 2, script);
    let input_id = append_queued_input(&env, "in-unk-1", "unknown turn start");
    env.fake.push_turn_result(
        &env.id,
        TurnStartResult::Unknown {
            reason: "transport dropped before reply".into(),
        },
    );

    // Start the session and run `begin_run` with the scripted `Unknown` response.
    env.actor.maybe_start();
    let Msg::Permit(permit) = env._rx.recv().await.unwrap() else {
        panic!("expected Permit");
    };
    env.actor.on_permit(permit).await;
    let Msg::Started {
        pgen,
        start,
        result,
        usage_epoch,
        approval_guards,
    } = env._rx.recv().await.unwrap()
    else {
        panic!("expected Started");
    };
    env.actor
        .on_started(pgen, start, result, usage_epoch, approval_guards)
        .await;
    env.actor.session.pending_starts -= 1;
    env.actor.sync_runtime();

    // Settled back to Idle with workspace_hold released and no synthetic empty turn id recorded.
    assert!(env.actor.phase.is_idle());
    assert!(!env.actor.phase.has_workspace_hold());
    drop(
        crate::worktree::lease::try_lease(&env.work_dir)
            .expect("workspace_hold must be released after Unknown start settlement"),
    );
    assert!(
        env.actor.session.turn_runs.is_empty(),
        "Unknown turn start must not insert a synthetic empty turn id into turn_runs"
    );
    assert_eq!(env.host.runtime_of(&env.id).unwrap().screen_turn_id, None);

    // Verify durable log recorded KnownUnknown delivery, Resend request, and RunFinished.
    let lines = env.host.inner.store.read_after(&env.id, 0).unwrap();
    assert!(lines.iter().any(|l| matches!(
        &l.event,
        LogEvent::InputDelivered(d)
            if d.input_id == input_id && d.outcome == goat2_contracts::DeliveryOutcome::KnownUnknown
    )));
    assert!(lines.iter().any(|l| matches!(
        &l.event,
        LogEvent::RequestOpened(r) if r.kind == RequestKind::Resend
    )));
    assert!(lines.iter().any(|l| matches!(
        &l.event,
        LogEvent::RunFinished(f) if f.outcome == RunOutcome::KnownUnknown
    )));
}
