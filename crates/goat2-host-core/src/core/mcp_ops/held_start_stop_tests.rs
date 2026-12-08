//! Review follow-ups for stopping a start held inside begin_run: a stop or cancel never waits on
//! the engine's interrupt, keeps the Pool brain deadline of the call it came from, and a stop
//! without hold leaves the queue open once the engine accepted the turn.

use std::time::Duration;

use goat2_contracts::{ClientFrame, LogEvent, RunId, RunOutcome, StoppedBy, ThreadId};
use goat2_host_ports::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE, wall_now_ms};

use super::task_cancel_pending_start_tests::{
    Fixture, HANG_GUARD, REASON, assert_nothing_left, cancel_args, fixture, gate_hook,
    run_finished, send_input, send_input_as,
};
use crate::api::{McpHost, Reason, SurfaceResult, ThreadStopArgs};
use crate::engine::fake::FakeCall;

/// A fixture whose child's engine turn start is held once it is armed.
async fn armed_fixture() -> (Fixture, tokio::sync::mpsc::UnboundedReceiver<RunId>) {
    let (armed_tx, armed_rx) = tokio::sync::mpsc::unbounded_channel();
    let fx = fixture(|opts| {
        opts.after_start_dispatch_arm_hook = Some(gate_hook(armed_tx, None));
    })
    .await;
    (fx, armed_rx)
}

/// Sends the child an input and returns its run once the engine holds its start.
async fn held_start(
    fx: &Fixture,
    armed: &mut tokio::sync::mpsc::UnboundedReceiver<RunId>,
) -> RunId {
    send_input(&fx.host, &fx.child).await;
    let run = tokio::time::timeout(HANG_GUARD, armed.recv())
        .await
        .expect("the child arms its turn start")
        .expect("hook sender alive");
    assert_eq!(
        fx.fake.turn_starts_held_by_all(),
        1,
        "the child's actor waits inside the engine's start_turn"
    );
    run
}

fn session_shut_down(fx: &Fixture, thread: &ThreadId) -> bool {
    fx.fake
        .calls()
        .iter()
        .any(|call| matches!(call, FakeCall::Shutdown { thread_id } if thread_id == thread))
}

fn interrupted(fx: &Fixture, thread: &ThreadId) -> bool {
    fx.fake
        .calls()
        .iter()
        .any(|call| matches!(call, FakeCall::Interrupt { thread_id, .. } if thread_id == thread))
}

/// Waits, on card updates, until the run's run.accepted is in the thread's log.
async fn run_accepted(
    fx: &Fixture,
    cards: &mut tokio::sync::broadcast::Receiver<crate::api::CardUpdate>,
    thread: &ThreadId,
    run: &RunId,
) {
    tokio::time::timeout(HANG_GUARD, async {
        loop {
            let accepted = fx
                .host
                .inner
                .store
                .read_after(thread, 0)
                .unwrap()
                .into_iter()
                .any(|line| matches!(line.event, LogEvent::RunAccepted(a) if a.run_id == *run));
            if accepted {
                return;
            }
            match cards.recv().await {
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    panic!("card updates closed before run.accepted")
                }
            }
        }
    })
    .await
    .expect("the run is accepted");
}

/// A brain deadline whose wall clock is already past: refused at once.
fn passed_deadline() -> BrainDeadline {
    BrainDeadline {
        // discipline-allow: test-wall-clock BrainDeadline is on the real clocks by design; the past wall time decides here
        until: std::time::Instant::now() + Duration::from_secs(3600),
        until_wall_ms: 0,
    }
}

/// Waits until the real wall clock is past `deadline` (the brain deadline has no fake clock).
async fn wait_until_passed(deadline: BrainDeadline) {
    let wait = Duration::from_millis(deadline.until_wall_ms.saturating_sub(wall_now_ms()) + 1);
    tokio::task::spawn_blocking(move || {
        // discipline-allow: test-fixed-sleep waits for the real wall clock to pass a brain deadline, which has no fake clock; the caller asserts it passed
        std::thread::sleep(wait)
    })
    .await
    .unwrap();
}

#[tokio::test(start_paused = true)]
async fn task_cancel_answers_while_both_the_start_and_the_engine_interrupt_are_held() {
    let (fx, mut armed) = armed_fixture().await;
    let mut cards = fx.host.inner.cards_tx.subscribe();
    let start_hold = fx.fake.hold_all_turn_starts();
    let interrupt_hold = fx.fake.hold_interrupt_calls();
    let run = held_start(&fx, &mut armed).await;

    let result = tokio::time::timeout(
        HANG_GUARD,
        fx.host
            .task_cancel(&fx.caller, cancel_args(&fx.child, None)),
    )
    .await
    .expect("task.cancel must answer while the engine holds both its start and its interrupt");
    assert_eq!(fx.fake.turn_starts_held_by_all(), 1);
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("task.cancel failed: {result:?}");
    };
    assert_eq!(value["cancelled"], true, "{value}");
    assert_eq!(value["stoppedRunId"], serde_json::json!(run), "{value}");

    interrupt_hold.release();
    start_hold.release();
    let done = run_finished(&fx.host, &mut cards, &fx.child, &run).await;
    assert_eq!(done.outcome, RunOutcome::Interrupted, "{done:?}");
    assert_eq!(done.reason.as_deref(), Some(REASON), "{done:?}");
    assert_eq!(done.stopped_by, None, "{done:?}");
    assert_nothing_left(&fx.host, &fx.child).await;
    assert_eq!(fx.fake.turn_texts(&fx.child).len(), 1);
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn stop_thread_answers_while_both_the_start_and_the_engine_interrupt_are_held() {
    let (fx, mut armed) = armed_fixture().await;
    let mut cards = fx.host.inner.cards_tx.subscribe();
    let start_hold = fx.fake.hold_all_turn_starts();
    let interrupt_hold = fx.fake.hold_interrupt_calls();
    let run = held_start(&fx, &mut armed).await;

    let stopped = tokio::time::timeout(
        HANG_GUARD,
        crate::api::WsHost::command(
            &fx.host,
            ClientFrame::StopThread {
                req_id: "req-stop".into(),
                client_request_id: "cid-stop".into(),
                thread_id: fx.child.clone(),
                machine: None,
            },
        ),
    )
    .await
    .expect("StopThread must answer while the engine holds both its start and its interrupt");
    assert!(stopped.is_ok(), "{stopped:?}");
    assert_eq!(fx.fake.turn_starts_held_by_all(), 1);

    interrupt_hold.release();
    start_hold.release();
    let done = run_finished(&fx.host, &mut cards, &fx.child, &run).await;
    assert_eq!(done.outcome, RunOutcome::Interrupted, "{done:?}");
    assert_eq!(done.stopped_by, Some(StoppedBy::Person), "{done:?}");
    assert_eq!(fx.fake.turn_texts(&fx.child).len(), 1);
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_cancel_past_its_brain_deadline_leaves_a_held_start_alone() {
    let (fx, mut armed) = armed_fixture().await;
    let mut cards = fx.host.inner.cards_tx.subscribe();
    let start_hold = fx.fake.hold_all_turn_starts();
    let run = held_start(&fx, &mut armed).await;

    let refused = tokio::time::timeout(
        HANG_GUARD,
        CALL_BRAIN_DEADLINE.scope(
            passed_deadline(),
            fx.host.cancel_task(&fx.child, Some(REASON.into()), None),
        ),
    )
    .await
    .expect("a cancel past its brain deadline must answer");
    let Err(refusal) = refused else {
        panic!("a cancel past its brain deadline must be refused: {refused:?}");
    };
    assert_eq!(refusal.code, Reason::BrainFenced, "{}", refusal.message);

    start_hold.release();
    run_accepted(&fx, &mut cards, &fx.child, &run).await;
    assert!(
        fx.fake.active_turn(&fx.child).is_some(),
        "the start nobody may cancel any more runs"
    );
    assert!(
        !interrupted(&fx, &fx.child),
        "nothing interrupted the start after the deadline"
    );
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_deferred_capability_stop_taken_after_its_brain_deadline_is_dropped() {
    let (fx, mut armed) = armed_fixture().await;
    let mut cards = fx.host.inner.cards_tx.subscribe();
    let start_hold = fx.fake.hold_all_turn_starts();
    let run = held_start(&fx, &mut armed).await;

    let open = BrainDeadline {
        // discipline-allow: test-wall-clock BrainDeadline is on the real clocks by design; its wall time is the one that runs out here
        until: std::time::Instant::now() + Duration::from_secs(3600),
        until_wall_ms: wall_now_ms() + 1_000,
    };
    let answered = tokio::time::timeout(
        HANG_GUARD,
        CALL_BRAIN_DEADLINE.scope(
            open,
            fx.host.stop_for_capability_change(&fx.child, REASON.into()),
        ),
    )
    .await
    .expect("the capability stop must answer while the start is held");
    assert!(answered.is_ok(), "{answered:?}");
    // The call's deadline runs out while the start is still held.
    wait_until_passed(open).await;
    assert!(open.passed());
    assert_eq!(fx.fake.turn_starts_held_by_all(), 1);

    start_hold.release();
    let done = run_finished(&fx.host, &mut cards, &fx.child, &run).await;
    assert_eq!(done.outcome, RunOutcome::Interrupted, "{done:?}");
    assert_eq!(
        done.stopped_by,
        Some(StoppedBy::CapabilitiesChanged),
        "the out-of-band stop was decided in time: {done:?}"
    );
    assert_nothing_left(&fx.host, &fx.child).await;
    assert!(
        !session_shut_down(&fx, &fx.child),
        "the deferred capability stop came after its brain deadline and must not end the session"
    );
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_stop_without_hold_leaves_the_queue_open_once_the_start_was_accepted() {
    let (fx, mut armed) = armed_fixture().await;
    let mut cards = fx.host.inner.cards_tx.subscribe();
    let start_hold = fx.fake.hold_all_turn_starts();
    let run = held_start(&fx, &mut armed).await;

    let stopped = tokio::time::timeout(
        HANG_GUARD,
        fx.host.thread_stop(
            &fx.caller,
            ThreadStopArgs {
                thread_id: fx.child.clone(),
                host: None,
            },
        ),
    )
    .await
    .expect("thread.stop must answer while the start is held");
    assert!(stopped.is_ok(), "{stopped:?}");

    start_hold.release();
    let done = run_finished(&fx.host, &mut cards, &fx.child, &run).await;
    assert_eq!(done.outcome, RunOutcome::Interrupted, "{done:?}");
    assert_eq!(done.stopped_by, None, "{done:?}");
    assert!(
        !fx.host.is_queue_held(&fx.child),
        "thread.stop without hold must not hold the queue once the engine accepted the turn"
    );
    send_input_as(&fx.host, &fx.child, "after-stop", "the next piece of work").await;
    let next = tokio::time::timeout(HANG_GUARD, armed.recv())
        .await
        .expect("the next input starts: the queue stayed open")
        .expect("hook sender alive");
    assert_ne!(next, run);
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_stop_without_hold_keeps_an_unaccepted_start_held() {
    let (entered_tx, mut entered_rx) = tokio::sync::mpsc::unbounded_channel();
    let (release_tx, release_rx) = tokio::sync::watch::channel(false);
    let fx = fixture(|opts| {
        opts.before_start_dispatch_hook = Some(gate_hook(entered_tx, Some(release_rx)));
    })
    .await;
    let mut cards = fx.host.inner.cards_tx.subscribe();
    send_input(&fx.host, &fx.child).await;
    let run = tokio::time::timeout(HANG_GUARD, entered_rx.recv())
        .await
        .expect("the child reaches its pre-dispatch hold")
        .expect("hook sender alive");

    let stopped = tokio::time::timeout(
        HANG_GUARD,
        fx.host.thread_stop(
            &fx.caller,
            ThreadStopArgs {
                thread_id: fx.child.clone(),
                host: None,
            },
        ),
    )
    .await
    .expect("thread.stop must answer while the start is being prepared");
    assert!(stopped.is_ok(), "{stopped:?}");

    release_tx.send_replace(true);
    let done = run_finished(&fx.host, &mut cards, &fx.child, &run).await;
    assert_eq!(done.outcome, RunOutcome::Interrupted, "{done:?}");
    assert_eq!(done.reason.as_deref(), Some("stopped"), "{done:?}");
    assert_eq!(done.stopped_by, None, "{done:?}");
    assert_nothing_left(&fx.host, &fx.child).await;
    assert!(
        fx.host.is_queue_held(&fx.child),
        "a start that never ran keeps its input queued under a hold"
    );
    assert!(
        fx.fake
            .turn_attempts()
            .iter()
            .all(|(thread, _)| thread != &fx.child),
        "the engine never got the turn"
    );
    fx.host.shutdown().await;
}
