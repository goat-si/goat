//! Review follow-ups for stopping a start held inside begin_run: a stop or cancel never waits on
//! the engine's interrupt, keeps the Pool brain deadline of the call it came from, and a stop
//! without hold leaves the queue open once the engine accepted the turn.

use crate::HostMcp as _;
use std::time::Duration;

use goat2_contracts::{ClientFrame, LogEvent, RunId, RunOutcome, StoppedBy, ThreadId};
use goat2_engine_api::brain_deadline::test_clock;
use goat2_host_ports::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE};

use super::task_cancel_pending_start_tests::{
    Fixture, HANG_GUARD, REASON, assert_nothing_left, cancel_args, fixture, gate_hook,
    run_finished, send_input, send_input_as, worker_of,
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
pub(super) async fn run_accepted(
    fx: &Fixture,
    cards: &mut tokio::sync::broadcast::Receiver<crate::api::CardUpdate>,
    thread: &ThreadId,
    run: &RunId,
) {
    tokio::time::timeout(HANG_GUARD, async {
        loop {
            let accepted = fx
                .host
                .store()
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

/// A call's brain deadline far ahead on the real clocks; a test runs it out with
/// [test_clock::expire] at the exact point it needs.
fn open_deadline() -> BrainDeadline {
    test_clock::deadline(Duration::from_secs(3600))
}

/// A call's brain deadline that has already run out.
fn passed_deadline() -> BrainDeadline {
    let deadline = open_deadline();
    test_clock::expire(deadline);
    deadline
}

#[tokio::test(start_paused = true)]
async fn task_cancel_answers_while_both_the_start_and_the_engine_interrupt_are_held() {
    let (fx, mut armed) = armed_fixture().await;
    let mut cards = fx.host.subscribe_card_updates();
    let start_hold = fx.fake.hold_all_turn_starts();
    let interrupt_hold = fx.fake.hold_interrupt_calls();
    let run = held_start(&fx, &mut armed).await;

    let result = tokio::time::timeout(
        HANG_GUARD,
        fx.host
            .mcp()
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
    let mut cards = fx.host.subscribe_card_updates();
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
                expected_run_id: None,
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
    let mut cards = fx.host.subscribe_card_updates();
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
    let mut cards = fx.host.subscribe_card_updates();
    let start_hold = fx.fake.hold_all_turn_starts();
    let run = held_start(&fx, &mut armed).await;

    let open = open_deadline();
    assert!(!open.passed());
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
    // The call's deadline runs out while the start is still held, before the actor can take the
    // deferred stop: it takes it only once begin_run is done.
    test_clock::expire(open);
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
    let mut cards = fx.host.subscribe_card_updates();
    let start_hold = fx.fake.hold_all_turn_starts();
    let run = held_start(&fx, &mut armed).await;

    let stopped = tokio::time::timeout(
        HANG_GUARD,
        fx.host.mcp().thread_stop(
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
    let mut cards = fx.host.subscribe_card_updates();
    send_input(&fx.host, &fx.child).await;
    let run = tokio::time::timeout(HANG_GUARD, entered_rx.recv())
        .await
        .expect("the child reaches its pre-dispatch hold")
        .expect("hook sender alive");

    let stopped = tokio::time::timeout(
        HANG_GUARD,
        fx.host.mcp().thread_stop(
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

/// Presses Stop for one run. A Stop that waits behind a held start fails here.
async fn stop_run(fx: &Fixture, key: &str, expected: &RunId) -> crate::api::CommandReply {
    stop_run_of(fx, &fx.child, key, expected).await
}

async fn stop_run_of(
    fx: &Fixture,
    thread: &ThreadId,
    key: &str,
    expected: &RunId,
) -> crate::api::CommandReply {
    let frame = ClientFrame::StopThread {
        req_id: format!("req-{key}"),
        client_request_id: format!("cid-{key}"),
        thread_id: thread.clone(),
        machine: None,
        expected_run_id: Some(expected.clone()),
    };
    tokio::time::timeout(HANG_GUARD, crate::api::WsHost::command(&fx.host, frame))
        .await
        .expect("a fenced Stop must answer")
}

#[tokio::test(start_paused = true)]
async fn a_late_stop_never_touches_a_newer_start_or_run() {
    let (fx, mut armed) = armed_fixture().await;
    let mut cards = fx.host.subscribe_card_updates();
    let start_hold = fx.fake.hold_all_turn_starts();
    let run = held_start(&fx, &mut armed).await;
    let older = RunId::new("run-before");

    // While the engine still holds the newer start, and once that runs.
    let refused = stop_run(&fx, "held", &older).await.unwrap_err();
    assert_eq!(refused.reason, "stale_run");
    assert_eq!(fx.fake.turn_starts_held_by_all(), 1);
    start_hold.release();
    run_accepted(&fx, &mut cards, &fx.child, &run).await;
    let refused = stop_run(&fx, "running", &older).await.unwrap_err();
    assert_eq!(refused.reason, "stale_run");
    assert!(fx.fake.active_turn(&fx.child).is_some());
    assert!(!interrupted(&fx, &fx.child));
    assert!(!fx.host.is_queue_held(&fx.child));

    // The run it does name stops.
    stop_run(&fx, "named", &run).await.unwrap();
    let done = run_finished(&fx.host, &mut cards, &fx.child, &run).await;
    assert_eq!(done.outcome, RunOutcome::Interrupted, "{done:?}");
    assert_eq!(done.stopped_by, Some(StoppedBy::Person), "{done:?}");

    // The same click again, after the person started the next run.
    send_input_as(&fx.host, &fx.child, "next-input", "go on").await;
    let next = tokio::time::timeout(HANG_GUARD, armed.recv())
        .await
        .expect("the next run starts")
        .unwrap();
    run_accepted(&fx, &mut cards, &fx.child, &next).await;
    let refused = stop_run(&fx, "again", &run).await.unwrap_err();
    assert_eq!(refused.reason, "stale_run");
    assert!(fx.fake.active_turn(&fx.child).is_some());
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_stop_naming_a_held_start_stops_it_and_holds_the_queue() {
    let (fx, mut armed) = armed_fixture().await;
    let mut cards = fx.host.subscribe_card_updates();
    let start_hold = fx.fake.hold_all_turn_starts();
    let run = held_start(&fx, &mut armed).await;

    stop_run(&fx, "named", &run).await.unwrap();
    assert_eq!(fx.fake.turn_starts_held_by_all(), 1);
    start_hold.release();
    let done = run_finished(&fx.host, &mut cards, &fx.child, &run).await;
    assert_eq!(done.outcome, RunOutcome::Interrupted, "{done:?}");
    // Its run is over by now: the rest of the Stop still happens.
    assert_nothing_left(&fx.host, &fx.child).await;
    assert!(fx.host.is_queue_held(&fx.child));
    fx.host.shutdown().await;
}

/// Newer input has no run yet while it waits for a slot or for its engine.
#[tokio::test(start_paused = true)]
async fn a_late_stop_leaves_input_that_waits_to_start_alone() {
    let fx = fixture(|opts| opts.max_starts = 1).await;
    let waiting = worker_of(&fx.host, &fx.dir, &fx.parent, "Waiting");
    fx.fake.hold_starts(true);
    let until = async |done: &dyn Fn() -> bool| {
        let polled = async {
            while !done() {
                // discipline-allow: test-fixed-sleep a step of a bounded poll on the fake engine's own state
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        tokio::time::timeout(HANG_GUARD, polled).await.unwrap();
    };
    send_input_as(&fx.host, &fx.child, "starting", "first").await;
    until(&|| fx.fake.starts_in_flight() == 1).await;
    // The only start is taken: this one waits for its turn.
    send_input_as(&fx.host, &waiting, "waiting", "second").await;

    let older = RunId::new("run-before");
    for (thread, key) in [(&fx.child, "starting"), (&waiting, "waiting")] {
        let refused = stop_run_of(&fx, thread, key, &older).await.unwrap_err();
        assert_eq!(refused.reason, "stale_run", "{key}");
        assert!(!fx.host.is_queue_held(thread), "{key}");
    }
    fx.fake.hold_starts(false);
    for thread in [&fx.child, &waiting] {
        until(&|| fx.fake.active_turn(thread).is_some()).await;
    }
    fx.host.shutdown().await;
}
