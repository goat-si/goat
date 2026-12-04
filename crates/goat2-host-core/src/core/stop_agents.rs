//! `stop_agents` (lane C C5-12) on the real host: stop chosen agents of one thread, each fenced by
//! the run the client saw. The frame's rules are on [goat2_contracts::ClientFrame::StopAgents].
//!
//! A thread target is an interrupt of that one child run ([Host::interrupt_thread] with
//! `hold_queue`), never `Msg::Stop`: it holds the child's queue as `stop_thread` does and does not
//! stop the child's own wait-mode children (their waits end with the run, the grandchildren keep
//! running). `stopped` means the run's `run.finished` is written; the command waits for that at
//! most [super::HostOptions::stop_agents_wait] (10 s), all targets at once, and answers `stopping` past it.
//! A target that answers `not_running` (or `failed`) is left alone: its queue is not held.
//!
//! A native target is fenced on the parent's active run; no driver can stop a single subagent yet
//! (the planned `EngineSession::stop_subagent`), so a native target whose run is active answers
//! `unsupported`. Whether the subagent belongs to this thread is the driver's answer once that
//! capability exists: the fold only knows subagents whose items completed, so an agent missing
//! from it may still be running and is not refused as `failed`.

use futures_util::future::join_all;
use goat2_contracts::{
    LogEvent, RunId, StopAgentResult, StopAgentStatus, StopAgentTarget, ThreadId,
};
use tokio::sync::broadcast::error::RecvError;
use tokio::time::Instant;

use super::Host;
use crate::api::{CommandError, InterruptArgs, InterruptStatus, Reason, ThreadLive, command_error};

/// One `stop_agents`: one result per target, in request order. A parent that does not exist
/// answers thread_not_found and stops nothing.
pub(crate) async fn stop_agents(
    host: &Host,
    parent: &ThreadId,
    targets: Vec<StopAgentTarget>,
) -> Result<Vec<StopAgentResult>, CommandError> {
    let Some(parent_fold) = host.inner.store.fold(parent) else {
        return Err(command_error(
            Reason::ThreadNotFound,
            format!("thread {parent} not found"),
        ));
    };
    let deadline = Instant::now() + host.inner.opts.stop_agents_wait;
    let parent_run = parent_fold.active_run_id.clone();
    let stops = targets.into_iter().map(|target| {
        let parent_run = parent_run.clone();
        async move {
            let (status, run_id) = match &target {
                StopAgentTarget::Thread {
                    thread_id,
                    expected_run_id,
                } => stop_child(host, parent, thread_id, expected_run_id, deadline).await,
                // Fenced on the parent's run; no driver has a single-subagent stop yet.
                StopAgentTarget::Native {
                    expected_run_id, ..
                } => {
                    if parent_run.as_ref() == Some(expected_run_id) {
                        (StopAgentStatus::Unsupported, None)
                    } else {
                        (StopAgentStatus::NotRunning, None)
                    }
                }
            };
            StopAgentResult {
                target,
                status,
                run_id,
            }
        }
    });
    Ok(join_all(stops).await)
}

/// A child thread target: interrupt its run `expected` (and hold its queue), then wait for that
/// run's `run.finished` until `deadline`.
async fn stop_child(
    host: &Host,
    parent: &ThreadId,
    child: &ThreadId,
    expected: &RunId,
    deadline: Instant,
) -> (StopAgentStatus, Option<RunId>) {
    let is_child = host
        .inner
        .store
        .card(child)
        .is_some_and(|c| c.parent.as_ref().is_some_and(|p| p.thread_id == *parent));
    if !is_child {
        return (StopAgentStatus::Failed, None);
    }
    // Subscribed before the interrupt, so the run's run.finished cannot be missed.
    let (mut live, _) = host.watch(child);
    let args = InterruptArgs {
        thread_id: child.clone(),
        run_id: Some(expected.clone()),
        reason: None,
        // A person's action from the agents view (latestRunOutcome stopped_by_person).
        stopped_by: Some(goat2_contracts::StoppedBy::Person),
        stop_cascade: false,
        client_request_id: None,
    };
    match host.interrupt_thread(args, true).await {
        Err(_) => (StopAgentStatus::Failed, None),
        Ok(outcome) if outcome.status != InterruptStatus::Interrupted => {
            (StopAgentStatus::NotRunning, None)
        }
        Ok(_) => {
            let status = if finished(host, child, expected, &mut live, deadline).await {
                StopAgentStatus::Stopped
            } else {
                StopAgentStatus::Stopping
            };
            (status, Some(expected.clone()))
        }
    }
}

/// True once run `expected` of `id` has ended (its run.finished line, or the fold no longer has
/// it active), false if it is still active at `deadline`.
async fn finished(
    host: &Host,
    id: &ThreadId,
    expected: &RunId,
    live: &mut tokio::sync::broadcast::Receiver<ThreadLive>,
    deadline: Instant,
) -> bool {
    let ended = || {
        host.inner
            .store
            .fold(id)
            .is_none_or(|f| f.active_run_id.as_ref() != Some(expected))
    };
    if ended() {
        return true;
    }
    loop {
        match tokio::time::timeout_at(deadline, live.recv()).await {
            Err(_) => return ended(),
            Ok(Ok(ThreadLive::Line(line))) => {
                if matches!(&line.event, LogEvent::RunFinished(f) if f.run_id == *expected) {
                    return true;
                }
            }
            Ok(Ok(_)) => {}
            Ok(Err(RecvError::Lagged(_))) => {
                if ended() {
                    return true;
                }
            }
            Ok(Err(RecvError::Closed)) => return ended(),
        }
    }
}
