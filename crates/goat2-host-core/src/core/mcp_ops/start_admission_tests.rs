//! Stops and cancels ordered against start admission: a stop that arrives while a start is still
//! entering begin_run (not yet registered as pending) prevents it before the engine sees it, and
//! a late out-of-band interrupt sent for an older start never lands on a newer one.
//!
//! The admission tests call the host entry points every surface goes through
//! (`Host::cancel_task` for task.cancel, peer cancel and the bot stops; `Host::stop_thread` for
//! StopThread, thread.stop and peer stop), so their first poll deterministically reaches them.

use std::future::Future;
use std::task::Poll;

use goat2_contracts::{LogEvent, RunId, RunOutcome, StoppedBy, ThreadId};

use super::held_start_stop_tests::run_accepted;
use super::task_cancel_pending_start_tests::{
    Fixture, HANG_GUARD, REASON, assert_nothing_left, cancel_args, fixture, gate_hook,
    run_finished, send_input,
};
use crate::api::McpHost;
use crate::core::actor::{CancelTaskOutcome, Msg};

/// Polls `fut` once: it must be waiting (here, queued behind the start it races).
async fn assert_waits<F>(fut: &mut F)
where
    F: Future + Unpin,
    F::Output: std::fmt::Debug,
{
    let polled =
        std::future::poll_fn(|cx| Poll::Ready(std::pin::Pin::new(&mut *fut).poll(cx))).await;
    assert!(
        polled.is_pending(),
        "answered before the start went on: {polled:?}"
    );
}

fn finished_in_log(fx: &Fixture, thread: &ThreadId, run: &RunId) -> bool {
    fx.host
        .inner
        .store
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .any(|line| matches!(line.event, LogEvent::RunFinished(done) if done.run_id == *run))
}

/// A fixture whose child pauses right before its start is registered as pending.
async fn entering_fixture() -> (
    Fixture,
    tokio::sync::mpsc::UnboundedReceiver<RunId>,
    tokio::sync::watch::Sender<bool>,
) {
    let (entered_tx, entered_rx) = tokio::sync::mpsc::unbounded_channel();
    let (release_tx, release_rx) = tokio::sync::watch::channel(false);
    let fx = fixture(|opts| {
        opts.before_start_registration_hook = Some(gate_hook(entered_tx, Some(release_rx)));
    })
    .await;
    (fx, entered_rx, release_tx)
}

#[tokio::test(start_paused = true)]
async fn task_cancel_while_a_start_enters_begin_run_stops_it_before_the_engine() {
    let (fx, mut entered, release) = entering_fixture().await;
    let mut cards = fx.host.inner.cards_tx.subscribe();
    // A start that reaches the engine waits here for good: the cancel must keep it away.
    let engine_hold = fx.fake.hold_all_turn_starts();
    send_input(&fx.host, &fx.child).await;
    let run = tokio::time::timeout(HANG_GUARD, entered.recv())
        .await
        .expect("the child enters begin_run")
        .expect("hook sender alive");

    let mut cancel = Box::pin(fx.host.cancel_task(&fx.child, Some(REASON.into()), None));
    assert_waits(&mut cancel).await;
    release.send_replace(true);
    let result = tokio::time::timeout(HANG_GUARD, cancel)
        .await
        .expect("task.cancel must answer: the start it raced must never reach the engine");
    assert_eq!(
        result,
        Ok(CancelTaskOutcome {
            cancelled: true,
            status: "cancelled",
            stopped_run_id: Some(run.clone()),
        })
    );

    let done = run_finished(&fx.host, &mut cards, &fx.child, &run).await;
    assert_eq!(done.outcome, RunOutcome::Interrupted, "{done:?}");
    assert_eq!(done.reason.as_deref(), Some(REASON), "{done:?}");
    assert_eq!(done.stopped_by, None, "{done:?}");
    assert_eq!(
        fx.fake.turn_starts_held_by_all(),
        0,
        "the engine never got the start"
    );
    assert!(
        fx.fake
            .turn_attempts()
            .iter()
            .all(|(thread, _)| thread != &fx.child)
    );
    assert_nothing_left(&fx.host, &fx.child).await;
    assert!(
        fx.host.is_queue_held(&fx.child),
        "the input waits under a hold"
    );
    drop(engine_hold);
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn stop_thread_while_a_start_enters_begin_run_stops_it_before_the_engine() {
    let (fx, mut entered, release) = entering_fixture().await;
    let mut cards = fx.host.inner.cards_tx.subscribe();
    let engine_hold = fx.fake.hold_all_turn_starts();
    send_input(&fx.host, &fx.child).await;
    let run = tokio::time::timeout(HANG_GUARD, entered.recv())
        .await
        .expect("the child enters begin_run")
        .expect("hook sender alive");

    let mut stop = Box::pin(fx.host.stop_thread(&fx.child, true));
    assert_waits(&mut stop).await;
    release.send_replace(true);
    let result = tokio::time::timeout(HANG_GUARD, stop)
        .await
        .expect("StopThread must answer: the start it raced must never reach the engine");
    assert_eq!(result, Ok(Some(run.clone())));

    let done = run_finished(&fx.host, &mut cards, &fx.child, &run).await;
    assert_eq!(done.outcome, RunOutcome::Interrupted, "{done:?}");
    assert_eq!(done.reason.as_deref(), Some("stopped"), "{done:?}");
    assert_eq!(done.stopped_by, Some(StoppedBy::Person), "{done:?}");
    assert_eq!(
        fx.fake.turn_starts_held_by_all(),
        0,
        "the engine never got the start"
    );
    assert!(
        fx.fake
            .turn_attempts()
            .iter()
            .all(|(thread, _)| thread != &fx.child)
    );
    assert!(
        fx.host.is_queue_held(&fx.child),
        "the input waits under a hold"
    );
    drop(engine_hold);
    fx.host.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_late_out_of_band_interrupt_never_lands_on_a_newer_start() {
    let (armed_tx, mut armed) = tokio::sync::mpsc::unbounded_channel();
    let (before_tx, mut before) = tokio::sync::mpsc::unbounded_channel();
    let (late_tx, mut late) = tokio::sync::mpsc::unbounded_channel();
    let (deliver_tx, deliver_rx) = tokio::sync::watch::channel(false);
    let fx = fixture(|opts| {
        opts.after_start_dispatch_arm_hook = Some(gate_hook(armed_tx, None));
        opts.before_start_dispatch_hook = Some(gate_hook(before_tx, None));
        opts.before_out_of_band_interrupt_hook = Some(gate_hook(late_tx, Some(deliver_rx)));
    })
    .await;
    // As Codex: an interrupt that names no turn cancels whatever start the session holds then.
    fx.fake.empty_interrupts_cancel_held_starts(true);
    let mut cards = fx.host.inner.cards_tx.subscribe();
    let first_hold = fx.fake.hold_all_turn_starts();
    let interrupt_hold = fx.fake.hold_interrupt_calls();
    send_input(&fx.host, &fx.child).await;
    let first = tokio::time::timeout(HANG_GUARD, armed.recv())
        .await
        .expect("the first start dispatches")
        .expect("hook sender alive");
    assert_eq!(fx.fake.turn_starts_held_by_all(), 1);

    // The cancel answers; its detached interrupt finds the first start still in flight (the
    // actor waits on its own interrupt) and is paused right after that check.
    let cancelled = tokio::time::timeout(
        HANG_GUARD,
        fx.host
            .task_cancel(&fx.caller, cancel_args(&fx.child, None)),
    )
    .await
    .expect("task.cancel answers");
    assert!(cancelled.is_ok(), "{cancelled:?}");
    let paused = tokio::time::timeout(HANG_GUARD, late.recv())
        .await
        .expect("the detached interrupt passed its in-flight check")
        .expect("hook sender alive");
    assert_eq!(paused, first);

    // The first start settles through the actor's own interrupt.
    interrupt_hold.release();
    let done = run_finished(&fx.host, &mut cards, &fx.child, &first).await;
    assert_eq!(done.outcome, RunOutcome::Interrupted, "{done:?}");

    // A newer start of the same thread gets as far as its dispatch.
    let second_hold = fx.fake.hold_all_turn_starts();
    let (reply, _unawaited) = tokio::sync::oneshot::channel();
    assert!(fx.host.send(&fx.child, Msg::ResumeQueue(reply)));
    let second = loop {
        let run = tokio::time::timeout(HANG_GUARD, before.recv())
            .await
            .expect("the newer start reaches its dispatch")
            .expect("hook sender alive");
        if run != first {
            break run;
        }
    };

    // Only now is the late interrupt for the first start delivered.
    deliver_tx.send_replace(true);
    let armed_second = loop {
        let run = tokio::time::timeout(HANG_GUARD, armed.recv())
            .await
            .expect("the newer start dispatches")
            .expect("hook sender alive");
        if run != first {
            break run;
        }
    };
    assert_eq!(armed_second, second);
    second_hold.release();
    run_accepted(&fx, &mut cards, &fx.child, &second).await;
    assert_eq!(
        fx.fake.starts_cancelled_by_empty_interrupts(),
        1,
        "only the first start was cancelled; the late interrupt for it must not cancel the newer one"
    );
    assert!(
        fx.fake.active_turn(&fx.child).is_some(),
        "the late interrupt for the first start must not cancel the newer one"
    );
    assert!(!finished_in_log(&fx, &fx.child, &second));
    drop(first_hold);
    fx.host.shutdown().await;
}
