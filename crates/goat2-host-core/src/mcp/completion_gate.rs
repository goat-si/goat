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

/// How long a launch or dispatch keeps the thread that waits on it busy without a result: as long
/// as a remote machine keeps trying to deliver one ([COMPLETION_WAKE_DEADLINE]). A worker that
/// vanished (its machine gone, its thread deleted) never holds its launcher's own wake for good.
const AWAITED_RESULT_MAX: Duration = COMPLETION_WAKE_DEADLINE;

/// How often a watcher holding a run end checks the thread again without a new log line: what
/// keeps the thread busy can end with none (an awaited launch deleted, its 24 h passing, a
/// launcher that refused the wake).
const HELD_RECHECK: Duration = if cfg!(test) {
    Duration::from_millis(100)
} else {
    Duration::from_secs(60)
};

/// How long a watcher of `thread_id` waits for its next log line before it checks a held run end.
pub(super) fn recheck_after(host: &Host, thread_id: &ThreadId) -> Duration {
    if host
        .inner
        .remote_dispatch
        .completion_gate(thread_id)
        .held
        .is_some()
    {
        HELD_RECHECK
    } else {
        COMPLETION_WAKE_DEADLINE
    }
}

/// One watched thread's held run end and last self-reported run, kept with the dispatch state so
/// a restart neither sends a wake it held nor drops the one still owed.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CompletionGate {
    /// The newest completed run end whose wake waits for the thread to go idle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<goat2_contracts::RunFinished>,
    /// The newest run that delivered a terminal `origin.report` (completed or failed) itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_run: Option<RunId>,
}

impl CompletionGate {
    fn is_empty(&self) -> bool {
        self.held.is_none() && self.reported_run.is_none()
    }
}

/// A launch or remote dispatch whose result the launching thread still waits on (it asked for a
/// completion wake). Settled by its first completed or failed report or run-end wake.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AwaitedResult {
    pub waiting_thread_id: ThreadId,
    /// The launched thread on this machine; none for a remote dispatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_thread_id: Option<ThreadId>,
    pub since_ms: i64,
}

/// What a watcher does with one run end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RunEndDecision {
    /// Wake the origin now.
    Deliver,
    /// The thread still has work in flight: wake once it goes idle.
    Hold,
    /// The run already delivered its own terminal report: nothing more to send.
    Settled,
}

/// The rule, free of state: a run that delivered its own terminal report is settled whatever its
/// outcome (one terminal delivery per run); otherwise only a completed run end may wait.
pub(super) fn decide_run_end(
    outcome: &RunOutcome,
    reported_terminal: bool,
    busy: bool,
) -> RunEndDecision {
    if reported_terminal {
        RunEndDecision::Settled
    } else if *outcome != RunOutcome::Completed {
        RunEndDecision::Deliver
    } else if busy {
        RunEndDecision::Hold
    } else {
        RunEndDecision::Deliver
    }
}

pub(super) fn is_terminal_report(status: OriginReportStatus) -> bool {
    matches!(
        status,
        OriginReportStatus::Completed | OriginReportStatus::Failed
    )
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl RemoteDispatchService {
    fn update_gate(&self, thread_id: &ThreadId, change: impl FnOnce(&mut CompletionGate)) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let gates = &mut guard.persisted.completion_gates;
        let mut gate = gates.remove(thread_id.as_str()).unwrap_or_default();
        change(&mut gate);
        if !gate.is_empty() {
            gates.insert(thread_id.as_str().to_owned(), gate);
        }
        self.persist_locked(&guard.persisted);
    }

    pub(super) fn completion_gate(&self, thread_id: &ThreadId) -> CompletionGate {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .persisted
            .completion_gates
            .get(thread_id.as_str())
            .cloned()
            .unwrap_or_default()
    }

    /// The caller's run delivered a terminal `origin.report`: its run end sends no wake, and a run
    /// end held from before it is settled by it.
    pub(super) fn record_terminal_report(&self, thread_id: &ThreadId, run_id: &RunId) {
        self.update_gate(thread_id, |gate| {
            gate.reported_run = Some(run_id.clone());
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
    pub(super) fn await_result(
        &self,
        correlation_id: &str,
        waiting: &ThreadId,
        local_thread_id: Option<&ThreadId>,
    ) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.persisted.awaited_results.insert(
            correlation_id.to_owned(),
            AwaitedResult {
                waiting_thread_id: waiting.clone(),
                local_thread_id: local_thread_id.cloned(),
                since_ms: now_ms(),
            },
        );
        self.persist_locked(&guard.persisted);
    }

    /// The result of `correlation_id` reached the thread that waits on it (or it never will).
    pub(super) fn settle_awaited(&self, correlation_id: &str) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if guard
            .persisted
            .awaited_results
            .remove(correlation_id)
            .is_some()
        {
            self.persist_locked(&guard.persisted);
        }
    }

    /// A dispatch kept under a new correlation id (the peer answered with its own).
    pub(super) fn rename_awaited(&self, from: &str, to: &str) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = guard.persisted.awaited_results.remove(from) {
            guard.persisted.awaited_results.insert(to.to_owned(), entry);
            self.persist_locked(&guard.persisted);
        }
    }

    /// Whether `thread_id` still waits on the result of a launch or dispatch of its own.
    fn awaits_results(&self, host: &Host, thread_id: &ThreadId) -> bool {
        let max_ms = i64::try_from(AWAITED_RESULT_MAX.as_millis()).unwrap_or(i64::MAX);
        let now = now_ms();
        let waiting: Vec<AwaitedResult> = {
            let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            guard
                .persisted
                .awaited_results
                .values()
                .filter(|a| &a.waiting_thread_id == thread_id)
                .filter(|a| now.saturating_sub(a.since_ms) < max_ms)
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
pub(super) fn thread_busy(host: &Host, thread_id: &ThreadId) -> bool {
    let Some(fold) = host.inner.store.fold(thread_id) else {
        return false;
    };
    fold.active_run_id.is_some()
        || !fold.starting_input_ids.is_empty()
        || !fold.queued_inputs.is_empty()
        || !fold.running_child_ids.is_empty()
        || host.inner.store.card(thread_id).is_some_and(|card| {
            card.goal
                .as_ref()
                .is_some_and(|goal| goal.status == goat2_contracts::ProviderGoalStatus::Active)
        })
        || host.inner.remote_dispatch.awaits_results(host, thread_id)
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
    let mut children: HashSet<ThreadId> = HashSet::new();
    let mut goal_active = false;
    let mut accepted: HashSet<goat2_contracts::InputId> = HashSet::new();
    for line in &lines {
        if line.seq < seq {
            match &line.event {
                LogEvent::ChildStarted(started) => {
                    children.insert(started.child_thread_id.clone());
                }
                LogEvent::ChildReported(reported) => {
                    children.remove(&reported.child_thread_id);
                }
                LogEvent::GoalUpdated(update) => {
                    goal_active = update.goal.as_ref().is_some_and(|goal| {
                        goal.status == goat2_contracts::ProviderGoalStatus::Active
                    });
                }
                LogEvent::InputAccepted(input) => {
                    accepted.insert(input.input_id.clone());
                }
                _ => {}
            }
        } else if line.seq > seq
            && let LogEvent::RunStarted(next) = &line.event
        {
            let went_on = next.input_ids.iter().any(|id| accepted.contains(id));
            return Some(went_on || !children.is_empty() || goal_active);
        }
    }
    Some(!children.is_empty() || goal_active)
}

/// Decides `finished` (at log position `seq`) for the watcher of `thread_id` and keeps the held
/// run end in step.
pub(super) async fn gate_run_end(
    host: &Host,
    thread_id: &ThreadId,
    finished: &goat2_contracts::RunFinished,
    seq: u64,
) -> RunEndDecision {
    let gate = host.inner.remote_dispatch.completion_gate(thread_id);
    let reported = gate.reported_run.as_ref() == Some(&finished.run_id);
    let busy = finished.outcome == RunOutcome::Completed
        && !reported
        && match busy_in_log(host, thread_id, seq).await {
            Some(busy) => busy || host.inner.remote_dispatch.awaits_results(host, thread_id),
            None => thread_busy(host, thread_id),
        };
    let decision = decide_run_end(&finished.outcome, reported, busy);
    let held = (decision == RunEndDecision::Hold).then(|| finished.clone());
    if held.is_some() || gate.held.is_some() {
        host.inner
            .remote_dispatch
            .set_held_completion(thread_id, held);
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
    let held = host.inner.remote_dispatch.completion_gate(thread_id).held?;
    if host.inner.store.last_seq(thread_id).unwrap_or(0) > read_seq {
        return None;
    }
    (!thread_busy(host, thread_id)).then_some(held)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reported_run_is_settled_and_only_a_completed_run_end_waits() {
        use RunEndDecision::*;
        let completed = RunOutcome::Completed;
        assert_eq!(decide_run_end(&completed, false, false), Deliver);
        assert_eq!(decide_run_end(&completed, false, true), Hold);
        for outcome in [
            RunOutcome::Failed,
            RunOutcome::Interrupted,
            RunOutcome::KnownUnknown,
        ] {
            for busy in [false, true] {
                assert_eq!(decide_run_end(&outcome, false, busy), Deliver);
            }
        }
        for outcome in [
            completed,
            RunOutcome::Failed,
            RunOutcome::Interrupted,
            RunOutcome::KnownUnknown,
        ] {
            for busy in [false, true] {
                assert_eq!(decide_run_end(&outcome, true, busy), Settled);
            }
        }
    }

    #[test]
    fn only_completed_and_failed_reports_are_terminal() {
        assert!(is_terminal_report(OriginReportStatus::Completed));
        assert!(is_terminal_report(OriginReportStatus::Failed));
        assert!(!is_terminal_report(OriginReportStatus::Progress));
        assert!(!is_terminal_report(OriginReportStatus::NeedsInput));
    }
}

/// Restart and goal handling with a real host: a held run end is saved with the dispatch state,
/// a watcher restored after a restart holds the run end it catches up on while the goal is still
/// active, and the thread going idle sends exactly one wake, for its newest run.
#[cfg(test)]
mod restart_tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use goat2_contracts::{
        EngineConfig, GoalUpdated, LogEvent, ModelSelection, ProviderGoal, ProviderGoalStatus,
        RunFinished, RunId, RunOutcome, RunStarted, RuntimeMode, ThreadId, ThreadKind,
    };

    use super::super::{LocalLaunchBinding, ReportDeliveryMode, spawn_local_completion_watcher};
    use crate::core::commands::{NewThread, create_thread};
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;

    const CORRELATION: &str = "corr-ow-restart";

    async fn open_host(dir: &tempfile::TempDir) -> Host {
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "t".into(),
                dir.path().display().to_string(),
            ),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript {
                auto_finish: false,
                ..Default::default()
            })),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        host
    }

    fn thread(host: &Host, dir: &tempfile::TempDir, title: &str) -> ThreadId {
        create_thread(
            host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: title.into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-5.3-codex".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::Auto,
                    cwd: dir.path().display().to_string(),
                },
                bot_work_kind: None,
            },
        )
        .unwrap()
        .id
    }

    fn run(host: &Host, tid: &ThreadId, run_id: &RunId) {
        host.append(
            tid,
            vec![LogEvent::RunStarted(RunStarted {
                run_id: run_id.clone(),
                input_ids: Vec::new(),
                generation: 1,
                engine_ref: None,
            })],
        )
        .unwrap();
        host.append(
            tid,
            vec![LogEvent::RunFinished(RunFinished {
                run_id: run_id.clone(),
                outcome: RunOutcome::Completed,
                stopped_by: None,
                reason: Some(format!("{run_id} ended")),
                token_usage: None,
                model_unavailable: None,
            })],
        )
        .unwrap();
    }

    fn goal(host: &Host, tid: &ThreadId, status: ProviderGoalStatus) {
        host.append(
            tid,
            vec![LogEvent::GoalUpdated(GoalUpdated {
                goal: Some(ProviderGoal {
                    objective: "land the lane".into(),
                    status,
                    tokens_used: None,
                    token_budget: None,
                    time_used_seconds: None,
                    checks: None,
                    last_check: None,
                }),
            })],
        )
        .unwrap();
    }

    fn completion_wakes(host: &Host, launcher: &ThreadId) -> Vec<String> {
        let prefix = format!("local-complete:{CORRELATION}:");
        host.inner
            .store
            .read_after(launcher, 0)
            .unwrap()
            .into_iter()
            .filter_map(|line| match line.event {
                LogEvent::InputAccepted(input) if input.client_request_id.starts_with(&prefix) => {
                    Some(input.client_request_id)
                }
                _ => None,
            })
            .collect()
    }

    async fn until(what: &str, mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "timed out: {what}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn held_run(host: &Host, tid: &ThreadId) -> Option<RunId> {
        host.inner
            .remote_dispatch
            .completion_gate(tid)
            .held
            .map(|held| held.run_id)
    }

    fn saved_seq(host: &Host, tid: &ThreadId) -> Option<u64> {
        let guard = host.inner.remote_dispatch.state.lock().unwrap();
        guard
            .persisted
            .local_launches
            .get(tid.as_str())
            .and_then(|binding| binding.completion_seq)
    }

    fn bind(host: &Host, launcher: &ThreadId, lane: &ThreadId) {
        let mut state = host.inner.remote_dispatch.state.lock().unwrap();
        state.persisted.local_launches.insert(
            lane.to_string(),
            LocalLaunchBinding {
                thread_id: lane.clone(),
                launcher_thread_id: launcher.clone(),
                correlation_id: CORRELATION.into(),
                notify_on_completion: true,
                report_delivery: ReportDeliveryMode::Wake,
                next_report_seq: 0,
                report_receipts: Default::default(),
                created_at: crate::util::now_rfc3339(),
                completion_seq: None,
            },
        );
        host.inner.remote_dispatch.persist_locked(&state.persisted);
    }

    #[tokio::test]
    async fn a_held_run_end_survives_a_host_restart_and_wakes_once_when_the_goal_ends() {
        let dir = tempfile::tempdir().unwrap();
        let host = open_host(&dir).await;
        let launcher = thread(&host, &dir, "launcher");
        let lane = thread(&host, &dir, "lane");
        bind(&host, &launcher, &lane);
        spawn_local_completion_watcher(
            host.clone(),
            lane.clone(),
            launcher.clone(),
            CORRELATION.into(),
            None,
        );

        // A turn of a loop ends while its goal is still active: held, nothing sent.
        goal(&host, &lane, ProviderGoalStatus::Active);
        let first = RunId::new("run-ow-1");
        run(&host, &lane, &first);
        until("first run end held", || {
            held_run(&host, &lane).as_ref() == Some(&first)
        })
        .await;

        // The watchers stop and the loop's next turn ends while nothing watches; then the host
        // stops and a new one opens the same data folder.
        host.inner.remote_dispatch.shutdown();
        let second = RunId::new("run-ow-2");
        run(&host, &lane, &second);
        assert!(saved_seq(&host, &lane).is_some());
        host.shutdown().await;
        drop(host);
        let host = open_host(&dir).await;

        // The restored watcher reads the saved state and catches up: the goal is still active,
        // so the newer run end replaces the held one and nothing is sent.
        until("second run end held after the restart", || {
            held_run(&host, &lane).as_ref() == Some(&second)
        })
        .await;
        assert!(completion_wakes(&host, &launcher).is_empty());

        // The goal completes and the thread is idle: one wake, for the newest run.
        goal(&host, &lane, ProviderGoalStatus::Complete);
        until("held run end released", || {
            !completion_wakes(&host, &launcher).is_empty() && held_run(&host, &lane).is_none()
        })
        .await;
        assert_eq!(
            completion_wakes(&host, &launcher),
            vec![format!("local-complete:{CORRELATION}:{second}")]
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn a_held_run_end_is_sent_when_what_it_waited_on_expires_without_a_log_line() {
        let dir = tempfile::tempdir().unwrap();
        let host = open_host(&dir).await;
        let launcher = thread(&host, &dir, "launcher");
        let lane = thread(&host, &dir, "lane");
        bind(&host, &launcher, &lane);
        spawn_local_completion_watcher(
            host.clone(),
            lane.clone(),
            launcher.clone(),
            CORRELATION.into(),
            None,
        );
        // The lane waits on a remote worker's result.
        host.inner
            .remote_dispatch
            .await_result("corr-ow-worker", &lane, None);
        let only = RunId::new("run-ow-only");
        run(&host, &lane, &only);
        until("run end held for the worker", || {
            held_run(&host, &lane).as_ref() == Some(&only)
        })
        .await;
        assert!(completion_wakes(&host, &launcher).is_empty());

        // The worker's wait runs out (its machine gone): nothing is appended to the lane's log.
        host.inner
            .remote_dispatch
            .state
            .lock()
            .unwrap()
            .persisted
            .awaited_results
            .get_mut("corr-ow-worker")
            .unwrap()
            .since_ms = 0;
        until("held run end sent by the recheck", || {
            !completion_wakes(&host, &launcher).is_empty()
        })
        .await;
        assert_eq!(
            completion_wakes(&host, &launcher),
            vec![format!("local-complete:{CORRELATION}:{only}")]
        );
        host.shutdown().await;
    }
}
