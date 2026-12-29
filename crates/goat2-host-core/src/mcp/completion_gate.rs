//! When a launched thread's run end wakes the thread that launched it (lane OW, owner 2026-12-07).
//!
//! A completed run end wakes the origin only when the thread has nothing left in flight: no run
//! active or queued, no running child (`Fold.runningChildIds`), no active goal, and no launch or
//! remote dispatch of its own still owing a result. Otherwise the wake is held (one per thread,
//! the newest run end) and sent once the thread goes idle. A run that already delivered a
//! terminal `origin.report` (completed or failed) is settled by that report and sends nothing
//! more. Failed, interrupted and unknown run ends, questions and failed workspace preparations
//! still wake at once.
//!
//! GOAT 1 reports a launched thread each time it goes idle and skips a run the thread went
//! straight on from (`apps/server/src/mcp/launchWatch.ts` `wentOn`/`discoverRuns` @ 98ff572b9c);
//! it does not hold for children or goals. Its agent terminal reports reach the inbox rather than
//! a wake, so the report plus run-end pair did not happen there
//! (`apps/server/src/remoteReports/RemoteDispatchCoordinator.ts:566-585` @ 98ff572b9c).

use super::*;
use goat2_engine_api::time::now_ms;

pub use goat2_host_ports::mcp::completion_rules::*;

/// How often a watcher holding a run end checks the thread again without a new log line: what
/// keeps the thread busy can end with none (an awaited launch deleted, its 24 h passing, a
/// launcher that refused the wake).
const HELD_RECHECK: Duration = if cfg!(any(test, feature = "test-support")) {
    Duration::from_millis(100)
} else {
    Duration::from_secs(60)
};

fn dispatch(host: &Host) -> &RemoteDispatchService {
    host.inner.mesh.remote_dispatch()
}

/// How long a watcher of `thread_id` waits for its next log line before it checks a held run end.
pub(super) fn recheck_after(host: &Host, thread_id: &ThreadId) -> Duration {
    if dispatch(host).completion_gate(thread_id).held.is_some() {
        HELD_RECHECK
    } else {
        COMPLETION_WAKE_DEADLINE
    }
}

impl RemoteDispatchService {
    fn lock_state(&self) -> std::sync::MutexGuard<'_, DispatchState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn update_gate(&self, thread_id: &ThreadId, change: impl FnOnce(&mut CompletionGate)) {
        let mut guard = self.lock_state();
        let gates = &mut guard.persisted.completion_gates;
        let mut gate = gates.remove(thread_id.as_str()).unwrap_or_default();
        change(&mut gate);
        if !gate.is_empty() {
            gates.insert(thread_id.as_str().to_owned(), gate);
        }
        self.persist_locked(&guard.persisted);
    }

    pub(super) fn completion_gate(&self, thread_id: &ThreadId) -> CompletionGate {
        self.lock_state()
            .persisted
            .completion_gates
            .get(thread_id.as_str())
            .cloned()
            .unwrap_or_default()
    }

    /// The caller's run delivered a terminal `origin.report`: its run end sends no wake, and a run
    /// end held from before it is settled by it.
    pub fn record_terminal_report(&self, thread_id: &ThreadId, run_id: &RunId) {
        self.update_gate(thread_id, |gate| {
            if !gate.reported_runs.contains(run_id) {
                gate.reported_runs.push(run_id.clone());
            }
            let excess = gate.reported_runs.len().saturating_sub(REPORTED_RUNS_KEPT);
            gate.reported_runs.drain(..excess);
            gate.held = None;
        });
    }

    pub(super) fn set_held_completion(
        &self,
        thread_id: &ThreadId,
        held: Option<goat2_contracts::RunFinished>,
    ) {
        self.update_gate(thread_id, |gate| gate.held = held);
    }

    /// `waiting` launched or dispatched `correlation_id` and asked to be woken with its result.
    pub fn await_result(
        &self,
        host: &Host,
        correlation_id: &str,
        waiting: &ThreadId,
        local_thread_id: Option<&ThreadId>,
    ) {
        let since_seq = host.inner.store.last_seq(waiting).unwrap_or(0);
        let now = now_ms();
        let mut guard = self.lock_state();
        let awaited = &mut guard.persisted.awaited_results;
        let keep_ms = i64::try_from(AWAITED_RESULT_MAX.as_millis() * 2).unwrap_or(i64::MAX);
        awaited.retain(|_, a| now.saturating_sub(a.since_ms) < keep_ms);
        awaited.insert(
            correlation_id.to_owned(),
            AwaitedResult {
                waiting_thread_id: waiting.clone(),
                local_thread_id: local_thread_id.cloned(),
                since_ms: now,
                since_seq,
                settled_seq: None,
            },
        );
        self.persist_locked(&guard.persisted);
    }

    /// The result of `correlation_id` reached the thread that waits on it (its wake is in that
    /// thread's log), or never will.
    pub fn settle_awaited(&self, host: &Host, correlation_id: &str) {
        let waiting = {
            let guard = self.lock_state();
            match guard.persisted.awaited_results.get(correlation_id) {
                Some(a) if a.settled_seq.is_none() => a.waiting_thread_id.clone(),
                _ => return,
            }
        };
        let settled_seq = host.inner.store.last_seq(&waiting).unwrap_or(0);
        let mut guard = self.lock_state();
        if let Some(a) = guard.persisted.awaited_results.get_mut(correlation_id)
            && a.settled_seq.is_none()
        {
            a.settled_seq = Some(settled_seq);
            self.persist_locked(&guard.persisted);
        }
    }

    /// Whether `thread_id` waits on the result of a launch or dispatch of its own: now (`at:
    /// None`), or at its log position `at`.
    pub fn awaits_results(&self, host: &Host, thread_id: &ThreadId, at: Option<u64>) -> bool {
        let now = now_ms();
        let waiting: Vec<AwaitedResult> = {
            let guard = self.lock_state();
            guard
                .persisted
                .awaited_results
                .values()
                .filter(|a| &a.waiting_thread_id == thread_id && a.counts(now))
                .filter(|a| match at {
                    Some(seq) => a.pending_at(seq),
                    None => a.settled_seq.is_none(),
                })
                .cloned()
                .collect()
        };
        waiting.iter().any(|a| match &a.local_thread_id {
            Some(local) => host.inner.store.card(local).is_some(),
            None => true,
        })
    }
}

/// Whether `thread_id` still has work in flight, so a completed run end is not its last word.
pub fn thread_busy(host: &Host, thread_id: &ThreadId) -> bool {
    let Some(fold) = host.inner.store.fold(thread_id) else {
        return false;
    };
    let card = host.inner.store.card(thread_id);
    // What an archived thread may not run is no work in flight (#7240).
    let archived = (card.as_ref()).is_some_and(|c| c.archived_at.is_some());
    let runs = |q| !archived || crate::core::queue_policy::runs_while_archived(q, &[]);
    fold.active_run_id.is_some()
        || !fold.starting_input_ids.is_empty()
        || fold.queued_inputs.iter().any(runs)
        || !fold.running_child_ids.is_empty()
        || host.inner.providers.is_failing_over(thread_id)
        || card.is_some_and(|card| {
            card.goal
                .as_ref()
                .is_some_and(|goal| goal.status == goat2_contracts::ProviderGoalStatus::Active)
        })
        || dispatch(host).awaits_results(host, thread_id, None)
}

/// Whether the thread was busy at the run end at log position `seq`, judged from the log as it
/// stood then. None when that run end is the end of the log: the thread's current state is then
/// the state at that run end. A watcher behind the log (lag, a catch-up after a restart) must not
/// judge an older run end by what happened after it:
/// - it is busy if a child it started was still unreported, or its goal was active;
/// - it went straight on (GOAT 1 `wentOn`, `apps/server/src/mcp/launchWatch.ts:420-436` @
///   98ff572b9c) when the next run carries an input accepted before this run ended.
///
/// A run started by a message that arrived after the thread went idle does not make the earlier
/// run end intermediate.
async fn busy_in_log(host: &Host, thread_id: &ThreadId, seq: u64) -> Option<bool> {
    if host.inner.store.last_seq(thread_id).unwrap_or(0) <= seq {
        return None;
    }
    let store = host.inner.store.clone();
    let tid = thread_id.clone();
    let lines = tokio::task::spawn_blocking(move || store.read_after(&tid, 0))
        .await
        .ok()
        .and_then(Result::ok)?;
    Some(busy_in_lines(&lines, seq))
}

/// Decides `finished` (at log position `seq`) for the watcher of `thread_id` and keeps the held
/// run end in step.
pub(super) async fn gate_run_end(
    host: &Host,
    thread_id: &ThreadId,
    finished: &goat2_contracts::RunFinished,
    seq: u64,
) -> RunEndDecision {
    let gate = dispatch(host).completion_gate(thread_id);
    let reported = gate.reported_runs.contains(&finished.run_id);
    let busy = finished.outcome == RunOutcome::Completed
        && !reported
        && match busy_in_log(host, thread_id, seq).await {
            Some(busy) => busy || dispatch(host).awaits_results(host, thread_id, Some(seq)),
            None => thread_busy(host, thread_id),
        };
    let mut decision = decide_run_end(&finished.outcome, reported, busy);
    // The thread goes on with another account, so this is not its last word.
    if decision == RunEndDecision::Deliver && host.follow(thread_id).goes_on(finished).await {
        decision = RunEndDecision::Hold;
    }
    let held = (decision == RunEndDecision::Hold).then(|| finished.clone());
    if held.is_some() || gate.held.is_some() {
        dispatch(host).set_held_completion(thread_id, held);
    }
    decision
}

/// The held run end of `thread_id` when it is due: the watcher has read the whole log (through
/// `read_seq`) and the thread has gone idle. A watcher behind the log decides the lines it has
/// not read first, so a later run end is never preceded by a stale release.
pub(super) fn due_held_completion(
    host: &Host,
    thread_id: &ThreadId,
    read_seq: u64,
) -> Option<goat2_contracts::RunFinished> {
    let held = dispatch(host).completion_gate(thread_id).held?;
    if host.inner.store.last_seq(thread_id).unwrap_or(0) > read_seq {
        return None;
    }
    (!thread_busy(host, thread_id)).then_some(held)
}

#[cfg(test)]
#[path = "completion_gate/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "completion_gate/restart_tests.rs"]
mod restart_tests;
