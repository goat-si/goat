//! A native target reaches the engine session, fenced on the run that started the work.

use std::time::Duration;

use goat2_contracts::TurnItemStatus;

use super::*;
use goat2_contracts::EngineDriver;
use goat2_engine_api::native_work::NativeTaskState;

use crate::core::live_work::tests::{Fixture, TaskSession, until};

async fn stop(f: &Fixture, id: &str, run: &RunId) -> (StopAgentStatus, Option<RunId>) {
    stop_as(f, EngineDriver::Codex, id, run).await
}

async fn stop_as(
    f: &Fixture,
    driver: EngineDriver,
    id: &str,
    run: &RunId,
) -> (StopAgentStatus, Option<RunId>) {
    let target = StopAgentTarget::Native {
        driver,
        subagent_id: id.into(),
        expected_run_id: run.clone(),
    };
    let result = stop_agents(&f.host, &f.thread, vec![target.clone()])
        .await
        .unwrap()
        .remove(0);
    assert_eq!(result.target, target);
    (result.status, result.run_id)
}

async fn show(f: &Fixture, id: &str) {
    f.update(id, TurnItemStatus::Running, None);
    until("the running task", || {
        matches!(
            f.host.native_task(&f.thread, id),
            NativeTaskState::Running(_)
        )
    })
    .await;
}

#[tokio::test]
async fn a_task_that_outlived_its_turn_is_stopped_by_the_engine() {
    let f = Fixture::idle().await;
    show(&f, "sub").await;
    let session = TaskSession::install(&f, true);

    let other = RunId::new("another-run");
    assert_eq!(
        stop(&f, "sub", &other).await,
        (StopAgentStatus::NotRunning, None)
    );
    let wrong = stop_as(&f, EngineDriver::Grok, "sub", &f.run).await;
    assert_eq!(wrong, (StopAgentStatus::Failed, None));
    assert!(session.stops.lock().unwrap().is_empty(), "nothing was sent");

    let stopped = stop(&f, "sub", &f.run).await;
    assert_eq!(stopped, (StopAgentStatus::Stopped, Some(f.run.clone())));
    assert_eq!(*session.stops.lock().unwrap(), ["sub"]);
    assert!(f.host.live_work(&f.thread).is_none());
    // It ended, and no run is active that could own an unknown one.
    assert_eq!(
        stop(&f, "sub", &f.run).await,
        (StopAgentStatus::NotRunning, None)
    );
    f.host.shutdown().await;
}

#[tokio::test]
async fn the_answer_says_what_the_engine_did() {
    let f = Fixture::running().await;
    show(&f, "sub").await;
    let unsupported = (StopAgentStatus::Unsupported, None);
    assert_eq!(stop(&f, "sub", &f.run).await, unsupported, "the default");

    TaskSession::install(&f, true);
    show(&f, "broken").await;
    assert_eq!(
        stop(&f, "broken", &f.run).await,
        (StopAgentStatus::Failed, None)
    );
    show(&f, "gone").await;
    assert_eq!(
        stop(&f, "gone", &f.run).await,
        (StopAgentStatus::NotRunning, None)
    );
    // The running turn may own work the host has not heard of. Its end is not visible here.
    let unseen = stop(&f, "unseen", &f.run).await;
    assert_eq!(unseen, (StopAgentStatus::Stopping, Some(f.run.clone())));
    f.host.shutdown().await;
}

#[tokio::test]
async fn a_task_that_does_not_end_in_time_is_still_stopping() {
    let f = Fixture::idle().await;
    show(&f, "sub").await;
    let session = TaskSession::install(&f, false);
    let target = StopTarget {
        driver: &EngineDriver::Codex,
        id: "sub",
        expected: &f.run,
        active: None,
    };
    let deadline = Instant::now() + Duration::from_millis(100);
    let answer = stop_native(&f.host, &f.thread, target, deadline).await;
    assert_eq!(answer, (StopAgentStatus::Stopping, Some(f.run.clone())));
    assert_eq!(*session.stops.lock().unwrap(), ["sub"]);
    assert_eq!(f.host.live_work(&f.thread).unwrap().total, 1);
    f.host.shutdown().await;
}

#[tokio::test]
async fn work_a_frame_leaves_out_keeps_its_own_fence() {
    let f = Fixture::running().await;
    for n in 0..70 {
        f.update(&format!("task-{n}"), TurnItemStatus::Running, None);
    }
    show(&f, "hidden").await;
    let listed = f.host.live_work(&f.thread).unwrap();
    assert_eq!((listed.items.len(), listed.total), (64, 71));
    f.finish().await;
    let second = f.next_run("2").await;
    let session = TaskSession::install(&f, true);
    // The run that is active now did not start it.
    assert_eq!(
        stop(&f, "hidden", &second).await,
        (StopAgentStatus::NotRunning, None)
    );
    assert!(session.stops.lock().unwrap().is_empty());
    let stopped = stop(&f, "hidden", &f.run).await;
    assert_eq!(stopped, (StopAgentStatus::Stopped, Some(f.run.clone())));
    f.host.shutdown().await;
}

#[tokio::test]
async fn a_task_that_only_left_the_list_is_not_called_stopped() {
    let f = Fixture::running().await;
    // Known by its row alone: the end of the turn takes it off the list, and nobody said it ended.
    f.start(f.item("row", TurnItemStatus::Running));
    until("the row", || {
        matches!(
            f.host.native_task(&f.thread, "row"),
            NativeTaskState::Running(_)
        )
    })
    .await;
    let session = TaskSession::install(&f, false);
    let answer = tokio::join!(stop(&f, "row", &f.run), async {
        until("the stop", || !session.stops.lock().unwrap().is_empty()).await;
        f.finish().await;
    })
    .0;
    assert_eq!(answer, (StopAgentStatus::Stopping, Some(f.run.clone())));
    f.host.shutdown().await;
}
