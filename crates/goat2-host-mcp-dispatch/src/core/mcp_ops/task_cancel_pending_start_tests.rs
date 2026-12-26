//! task.cancel while the child's actor sits inside begin_run, waiting on the engine's turn start
//! or on its pre-dispatch preparation. The cancel must answer at once, keep its reason, and the
//! child must never run the turn afterwards.
//!
//! The fixture and helpers are shared with the other cancel entry points' held-start tests (a
//! peer's cancel_thread, a bot's tools-changed stop).

use crate::HostMcp as _;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, EngineConfig, InputMode, ItemId, LogEvent, ModelSelection, ParentRef, RunFinished,
    RunId, RunOutcome, RuntimeMode, ThreadId, ThreadKind,
};
use serde_json::json;

use crate::api::{Caller, McpHost, SurfaceResult, TaskCancelArgs, ThreadStopArgs};
use crate::core::actor::{CancelTaskOutcome, Msg};
use crate::core::commands::{NewThread, ask, create_thread};
use crate::core::{Host, HostOptions, StartDispatchHook};
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};

/// Only a hang guard: the clock is paused, so it fires as soon as nothing else can run.
pub(crate) const HANG_GUARD: Duration = Duration::from_secs(600);
pub(crate) const REASON: &str = "Superseded by a newer task";

pub(crate) struct Fixture {
    pub(crate) dir: tempfile::TempDir,
    pub(crate) host: Host,
    pub(crate) fake: Arc<FakeEngine>,
    pub(crate) caller: Caller,
    /// The caller's thread, the child's parent.
    pub(crate) parent: ThreadId,
    pub(crate) child: ThreadId,
}

fn engine(dir: &tempfile::TempDir, kind_model: &str) -> EngineConfig {
    EngineConfig {
        additional_workspace_roots: None,
        interaction_mode: None,
        provider_instance_id: "codex".into(),
        model_selection: ModelSelection {
            instance_id: "codex".into(),
            model: kind_model.into(),
            options: None,
        },
        runtime_mode: RuntimeMode::FullAccess,
        cwd: dir.path().display().to_string(),
    }
}

pub(crate) async fn fixture(configure: impl FnOnce(&mut HostOptions)) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let mut opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    opts.bot_watchdog = false;
    configure(&mut opts);
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }));
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store, fake.clone(), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let parent = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Parent".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: engine(&dir, "gpt-5"),
            bot_work_kind: None,
        },
    )
    .unwrap();
    let parent_run = RunId::new("run_parent_cancel");
    host.runtime_update(&parent.id, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(parent_run.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let caller = Caller {
        process_generation: 1,
        thread_id: parent.id.clone(),
        run_id: parent_run,
        kind: ThreadKind::User,
    };
    let child = worker_of(&host, &dir, &parent.id, "Child task");
    Fixture {
        dir,
        host,
        fake,
        caller,
        parent: parent.id,
        child,
    }
}

/// A worker thread whose parent is `parent`.
pub(crate) fn worker_of(
    host: &Host,
    dir: &tempfile::TempDir,
    parent: &ThreadId,
    title: &str,
) -> ThreadId {
    create_thread(
        host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::Worker,
            side_chat_of: None,
            title: title.into(),
            bot_id: None,
            parent: Some(ParentRef {
                thread_id: parent.clone(),
                by_item_id: ItemId::new(format!("item-{title}")),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            engine: engine(dir, "gpt-5"),
            bot_work_kind: None,
        },
    )
    .unwrap()
    .id
}

/// A hook that reports each call on `entered` and then waits until `release` opens (a dropped
/// sender opens it too, so a failing test never strands the actor).
pub(crate) fn gate_hook(
    entered: tokio::sync::mpsc::UnboundedSender<RunId>,
    release: Option<tokio::sync::watch::Receiver<bool>>,
) -> StartDispatchHook {
    Arc::new(move |_thread, run| {
        let _ = entered.send(run.clone());
        let release = release.clone();
        Box::pin(async move {
            if let Some(mut release) = release {
                let _ = release.wait_for(|open| *open).await;
            }
        })
    })
}

pub(crate) async fn send_input(host: &Host, thread: &ThreadId) {
    send_input_as(host, thread, "cancel-pending-input", "do the work").await;
}

/// Sends `text` to `thread` as a follow-up under its own client request id `key`.
pub(crate) async fn send_input_as(host: &Host, thread: &ThreadId, key: &str, text: &str) {
    crate::api::WsHost::command(
        host,
        ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: thread.clone(),
            text: text.into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        },
    )
    .await
    .unwrap();
}

pub(crate) fn cancel_args(child: &ThreadId, key: Option<&str>) -> TaskCancelArgs {
    TaskCancelArgs {
        task_id: child.clone(),
        reason: Some(REASON.into()),
        client_request_id: key.map(str::to_owned),
        host: None,
    }
}

fn finished(host: &Host, thread: &ThreadId, run: &RunId) -> Option<RunFinished> {
    host.store()
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .find_map(|line| match line.event {
            LogEvent::RunFinished(done) if done.run_id == *run => Some(done),
            _ => None,
        })
}

/// Waits, on card updates, until the run's run.finished is in the child's log.
pub(crate) async fn run_finished(
    host: &Host,
    cards: &mut tokio::sync::broadcast::Receiver<crate::api::CardUpdate>,
    thread: &ThreadId,
    run: &RunId,
) -> RunFinished {
    tokio::time::timeout(HANG_GUARD, async {
        loop {
            if let Some(done) = finished(host, thread, run) {
                return done;
            }
            match cards.recv().await {
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    panic!("card updates closed before run.finished")
                }
            }
        }
    })
    .await
    .expect("the cancelled run must finish")
}

fn assert_cancel_answer(result: &SurfaceResult, child: &ThreadId, run: &RunId) {
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("task.cancel failed: {result:?}");
    };
    assert_eq!(value["taskId"], json!(child));
    assert_eq!(value["threadId"], json!(child));
    assert_eq!(value["cancelled"], true, "{value}");
    assert_eq!(value["status"], "cancelled", "{value}");
    assert_eq!(value["stoppedRunId"], json!(run), "{value}");
    assert_eq!(value["reason"], REASON, "{value}");
}

/// Waits until the child's out-of-band start interrupt was delivered to the engine (or
/// abandoned). It goes out detached, so a cancel never waits on the engine's driver
/// (`Host::spawn_start_interrupt`): the cancel's answer is not ordered after it, and whether it
/// already ran when the answer came depends on the scheduler.
async fn interrupt_settled(fx: &Fixture) {
    let (fence, generation) = fx
        .host
        .runtime_of(&fx.child)
        .map(|rt| (rt.start_interrupts.clone(), rt.process_generation))
        .expect("the child's runtime");
    tokio::time::timeout(HANG_GUARD, fence.settled(generation))
        .await
        .expect("the out-of-band interrupt is delivered or abandoned");
}

/// The run ended interrupted with the cancel's reason, not as a person's stop, and the child's
/// actor (asked after every message queued before, the cancel's included) has nothing left to
/// cancel: no run, nothing unheld in the queue.
async fn assert_cancelled_for_good(fx: &Fixture, done: &RunFinished) {
    assert_eq!(done.outcome, RunOutcome::Interrupted, "{done:?}");
    assert_eq!(done.reason.as_deref(), Some(REASON), "{done:?}");
    assert_eq!(done.stopped_by, None, "{done:?}");
    assert_nothing_left(&fx.host, &fx.child).await;
}

/// The thread's actor (asked after every message queued before it, an unawaited cancel's
/// included) has nothing left to cancel: no run, nothing unheld in the queue.
pub(crate) async fn assert_nothing_left(host: &Host, thread: &ThreadId) {
    let again = tokio::time::timeout(
        HANG_GUARD,
        ask(host, thread, |reply| Msg::CancelTask {
            reason: None,
            stopped_by: None,
            hold: false,
            reply,
        }),
    )
    .await
    .expect("the thread's actor must answer")
    .expect("the thread's actor answers a cancel");
    assert_eq!(
        again,
        CancelTaskOutcome {
            cancelled: false,
            status: "not_running",
            stopped_run_id: None,
        }
    );
    assert!(
        host.runtime_of(thread)
            .is_none_or(|rt| rt.active_run.is_none()),
        "the cancelled thread must not have a run"
    );
}

#[tokio::test(start_paused = true)]
async fn task_cancel_answers_while_engine_start_turn_is_held_and_the_turn_never_runs() {
    let (armed_tx, mut armed_rx) = tokio::sync::mpsc::unbounded_channel();
    let fx = fixture(|opts| {
        opts.after_start_dispatch_arm_hook = Some(gate_hook(armed_tx, None));
    })
    .await;
    let mut cards = fx.host.subscribe_card_updates();
    let hold = fx.fake.hold_all_turn_starts();
    send_input(&fx.host, &fx.child).await;
    let run = tokio::time::timeout(HANG_GUARD, armed_rx.recv())
        .await
        .expect("the child arms its turn start")
        .expect("hook sender alive");
    assert_eq!(
        fx.fake.turn_starts_held_by_all(),
        1,
        "the child's actor waits inside the engine's start_turn"
    );

    let cancel = fx.host.mcp().task_cancel(
        &fx.caller,
        cancel_args(&fx.child, Some("cancel-held-start")),
    );
    let result = tokio::time::timeout(HANG_GUARD, cancel)
        .await
        .expect("task.cancel must answer while the engine's turn start is still held");
    assert_eq!(
        fx.fake.turn_starts_held_by_all(),
        1,
        "the cancel answered before the engine's start was released"
    );
    assert_cancel_answer(&result, &fx.child, &run);
    interrupt_settled(&fx).await;
    assert_eq!(
        fx.fake.turn_starts_held_by_all(),
        1,
        "the interrupt came while the engine still held the start"
    );
    assert!(
        fx.fake.calls().iter().any(
            |call| matches!(call, FakeCall::Interrupt { thread_id, .. } if *thread_id == fx.child)
        ),
        "the held start is interrupted at the engine"
    );
    let replay = fx
        .host
        .mcp()
        .task_cancel(
            &fx.caller,
            cancel_args(&fx.child, Some("cancel-held-start")),
        )
        .await;
    assert_eq!(replay, result, "clientRequestId replays the first answer");

    hold.release();
    let done = run_finished(&fx.host, &mut cards, &fx.child, &run).await;
    assert_cancelled_for_good(&fx, &done).await;
    assert!(
        fx.fake.active_turn(&fx.child).is_none(),
        "a turn the engine accepted after the cancel is interrupted"
    );
    assert_eq!(
        fx.fake.turn_texts(&fx.child).len(),
        1,
        "no turn starts after the cancel"
    );
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn task_cancel_answers_during_pre_dispatch_and_start_turn_is_never_called() {
    let (entered_tx, mut entered_rx) = tokio::sync::mpsc::unbounded_channel();
    let (release_tx, release_rx) = tokio::sync::watch::channel(false);
    let fx = fixture(|opts| {
        opts.before_start_dispatch_hook = Some(gate_hook(entered_tx, Some(release_rx)));
    })
    .await;
    let mut cards = fx.host.subscribe_card_updates();
    send_input(&fx.host, &fx.child).await;
    let run = tokio::time::timeout(HANG_GUARD, entered_rx.recv())
        .await
        .expect("the child reaches its pre-dispatch hold")
        .expect("hook sender alive");

    let cancel = fx.host.mcp().task_cancel(
        &fx.caller,
        cancel_args(&fx.child, Some("cancel-pre-dispatch")),
    );
    let result = tokio::time::timeout(HANG_GUARD, cancel)
        .await
        .expect("task.cancel must answer while the child is still preparing its turn start");
    assert!(
        !*release_tx.borrow(),
        "the cancel answered before the pre-dispatch hold was released"
    );
    assert_cancel_answer(&result, &fx.child, &run);

    release_tx.send_replace(true);
    let done = run_finished(&fx.host, &mut cards, &fx.child, &run).await;
    assert_cancelled_for_good(&fx, &done).await;
    assert!(
        fx.fake
            .turn_attempts()
            .iter()
            .all(|(thread, _)| *thread != fx.child),
        "start_turn is never called for a start cancelled before dispatch"
    );
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn thread_stop_answers_while_engine_start_turn_is_held_and_the_turn_never_runs() {
    let (armed_tx, mut armed_rx) = tokio::sync::mpsc::unbounded_channel();
    let fx = fixture(|opts| {
        opts.after_start_dispatch_arm_hook = Some(gate_hook(armed_tx, None));
    })
    .await;
    let mut cards = fx.host.subscribe_card_updates();
    let hold = fx.fake.hold_all_turn_starts();
    send_input(&fx.host, &fx.child).await;
    let run = tokio::time::timeout(HANG_GUARD, armed_rx.recv())
        .await
        .expect("the child arms its turn start")
        .expect("hook sender alive");
    assert_eq!(fx.fake.turn_starts_held_by_all(), 1);

    let stop = fx.host.mcp().thread_stop(
        &fx.caller,
        ThreadStopArgs {
            thread_id: fx.child.clone(),
            host: None,
        },
    );
    let result = tokio::time::timeout(HANG_GUARD, stop)
        .await
        .expect("thread.stop must answer while the engine's turn start is still held");
    assert_eq!(
        fx.fake.turn_starts_held_by_all(),
        1,
        "the stop answered before the engine's start was released"
    );
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("thread.stop failed: {result:?}");
    };
    assert_eq!(value, json!({ "threadId": fx.child, "stoppedRunId": run }));

    hold.release();
    let done = run_finished(&fx.host, &mut cards, &fx.child, &run).await;
    assert_eq!(done.outcome, RunOutcome::Interrupted, "{done:?}");
    assert_eq!(
        done.stopped_by, None,
        "an agent's thread.stop is not a person's stop: {done:?}"
    );
    assert_nothing_left(&fx.host, &fx.child).await;
    assert_eq!(
        fx.fake.turn_texts(&fx.child).len(),
        1,
        "no turn starts after the stop"
    );
    fx.host.shutdown().await;
}
