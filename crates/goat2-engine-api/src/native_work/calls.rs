//! Calls into the session for one native task: stopping it, and reading what it wrote.

use goat2_contracts::{EngineDriver, RunId, StopAgentStatus, TurnItem, TurnItemBody};
use tokio::sync::broadcast::{Receiver, error::RecvError};
use tokio::time::{Instant, timeout_at};

use super::feed::NativeTaskState;
use super::rows::is_terminal;
use crate::{EngineError, EngineSession};

/// A native `stop_agents` target and what fences it.
pub struct StopTarget<'a> {
    pub driver: &'a EngineDriver,
    pub id: &'a str,
    /// The run the client saw it in.
    pub expected: &'a RunId,
    /// The thread's active run.
    pub active: Option<&'a RunId>,
}

/// Stop `target` in `session`, then wait for its reported end until `deadline`. Work the host knows to
/// run is fenced on the run that started it, which may have ended. Any other is fenced on the active
/// run: the engine may not have reported it yet, and whether it belongs to this thread is the
/// driver's answer.
///
/// `state` reads where the task is now, and `changes` (subscribed before this call) wakes when that may
/// have changed.
pub async fn stop_native_task<T: Clone>(
    session: &dyn EngineSession,
    target: &StopTarget<'_>,
    state: impl Fn() -> NativeTaskState,
    changes: &mut Receiver<T>,
    deadline: Instant,
) -> Result<StopAgentStatus, EngineError> {
    use NativeTaskState::{Ended, Running, Unknown};
    let known = match state() {
        Running(task) if task.run_id.as_ref() != Some(target.expected) => {
            return Ok(StopAgentStatus::NotRunning);
        }
        Running(task) if task.driver != *target.driver => return Ok(StopAgentStatus::Failed),
        Running(_) => true,
        Unknown if target.active == Some(target.expected) => false,
        Unknown | Ended => return Ok(StopAgentStatus::NotRunning),
    };
    match timeout_at(deadline, session.stop_subagent(target.id)).await {
        // The engine may still act on it: the client follows the work itself.
        Err(_) => return Ok(StopAgentStatus::Stopping),
        Ok(Err(EngineError::Unsupported(_))) => return Ok(StopAgentStatus::Unsupported),
        // It ended before the engine was asked, or the engine is gone.
        Ok(Err(EngineError::Unavailable(_))) => return Ok(StopAgentStatus::NotRunning),
        Ok(answer) => answer?,
    }
    // Only a reported end counts. Work the host never heard of has none it could see.
    if !known {
        return Ok(StopAgentStatus::Stopping);
    }
    loop {
        let last = Instant::now() >= deadline;
        match state() {
            Ended => return Ok(StopAgentStatus::Stopped),
            Running(_) if !last => {}
            Running(_) | Unknown => return Ok(StopAgentStatus::Stopping),
        }
        if let Ok(Err(RecvError::Closed)) = timeout_at(deadline, changes.recv()).await {
            return Ok(StopAgentStatus::Stopping);
        }
    }
}

/// The output the engine kept for a finished background task whose item has no result. What a running
/// task wrote so far is no result.
pub async fn missing_output(session: &dyn EngineSession, item: &TurnItem) -> Option<String> {
    let TurnItemBody::Subagent {
        subagent_id,
        result: None,
        ..
    } = &item.body
    else {
        return None;
    };
    if !is_terminal(&item.status) {
        return None;
    }
    session.read_task_output(subagent_id).await.ok().flatten()
}
