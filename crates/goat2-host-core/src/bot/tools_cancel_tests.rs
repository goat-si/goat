//! A bot's tools-changed stop ([super::tools::stop_running]) while one of its workers sits
//! inside begin_run waiting on the engine's turn start: the stop must answer while that start is
//! still held, and the worker's run records the tools change (never a person's stop).

use goat2_contracts::{RunOutcome, StoppedBy};

use crate::core::mcp_ops::task_cancel_pending_start_tests::{
    HANG_GUARD, assert_nothing_left, fixture, gate_hook, run_finished, send_input, worker_of,
};

#[tokio::test(start_paused = true)]
async fn tools_changed_stop_answers_while_a_workers_engine_start_is_held() {
    let (armed_tx, mut armed_rx) = tokio::sync::mpsc::unbounded_channel();
    let fx = fixture(|opts| {
        opts.after_start_dispatch_arm_hook = Some(gate_hook(armed_tx, None));
    })
    .await;
    let bot = fx.host.bots_snapshot()[0].clone();
    let worker = worker_of(&fx.host, &fx.dir, &bot.session_thread_id, "Bot worker");
    let mut cards = fx.host.inner.cards_tx.subscribe();
    let hold = fx.fake.hold_all_turn_starts();
    send_input(&fx.host, &worker).await;
    let run = tokio::time::timeout(HANG_GUARD, armed_rx.recv())
        .await
        .expect("the worker arms its turn start")
        .expect("hook sender alive");
    assert_eq!(
        fx.fake.turn_starts_held_by_all(),
        1,
        "the worker's actor waits inside the engine's start_turn"
    );

    let stopped = tokio::time::timeout(HANG_GUARD, super::tools::stop_running(&fx.host, &bot))
        .await
        .expect("the tools-changed stop must answer while the worker's engine start is still held");
    assert_eq!(
        fx.fake.turn_starts_held_by_all(),
        1,
        "the stop answered before the engine's start was released"
    );
    assert_eq!(stopped, vec![worker.clone()]);

    hold.release();
    let done = run_finished(&fx.host, &mut cards, &worker, &run).await;
    assert_eq!(done.outcome, RunOutcome::Interrupted, "{done:?}");
    assert_eq!(
        done.reason.as_deref(),
        Some(super::tools::stopped_reason(&bot).as_str()),
        "{done:?}"
    );
    assert_eq!(done.stopped_by, Some(StoppedBy::ToolsChanged), "{done:?}");
    assert_nothing_left(&fx.host, &worker).await;
    assert_eq!(
        fx.fake.turn_texts(&worker).len(),
        1,
        "no turn starts after the stop"
    );
    fx.host.shutdown().await;
}
