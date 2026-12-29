//! Restart and goal handling with a real host: a held run end is saved with the dispatch state,
//! a watcher restored after a restart holds the run end it catches up on while the goal is still
//! active, and the thread going idle sends exactly one wake, for its newest run.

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
                additional_workspace_roots: None,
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
    run_ending(host, tid, run_id, RunOutcome::Completed);
}

fn run_ending(host: &Host, tid: &ThreadId, run_id: &RunId, outcome: RunOutcome) {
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
            outcome,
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
        // discipline-allow: test-fixed-sleep bounded 10s polling interval in until() helper
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn held_run(host: &Host, tid: &ThreadId) -> Option<RunId> {
    host.inner
        .mesh
        .remote_dispatch()
        .completion_gate(tid)
        .held
        .map(|held| held.run_id)
}

fn saved_seq(host: &Host, tid: &ThreadId) -> Option<u64> {
    let guard = host.inner.mesh.remote_dispatch().state.lock().unwrap();
    guard
        .persisted
        .local_launches
        .get(tid.as_str())
        .and_then(|binding| binding.completion_seq)
}

fn bind(host: &Host, launcher: &ThreadId, lane: &ThreadId) {
    bind_with(host, launcher, lane, true);
}

fn bind_with(host: &Host, launcher: &ThreadId, lane: &ThreadId, notify_on_completion: bool) {
    let mut state = host.inner.mesh.remote_dispatch().state.lock().unwrap();
    state.persisted.local_launches.insert(
        lane.to_string(),
        LocalLaunchBinding {
            thread_id: lane.clone(),
            launcher_thread_id: launcher.clone(),
            correlation_id: CORRELATION.into(),
            notify_on_completion,
            report_delivery: ReportDeliveryMode::Wake,
            next_report_seq: 0,
            report_receipts: Default::default(),
            created_at: crate::util::now_rfc3339(),
            completion_seq: None,
        },
    );
    host.inner
        .mesh
        .remote_dispatch()
        .persist_locked(&state.persisted);
}

/// Defect C of #4182: a launch with `notifyOnCompletion: false` is watched after a restart too.
/// A completed run end sends nothing, a failed one wakes the launcher, and a run that failed
/// before this host watched such launches (no saved position) is not replayed.
#[tokio::test]
async fn an_opted_out_launch_is_watched_after_a_restart_for_failures_only() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(&dir).await;
    let launcher = thread(&host, &dir, "launcher");
    let lane = thread(&host, &dir, "lane");
    bind_with(&host, &launcher, &lane, false);
    run_ending(&host, &lane, &RunId::new("run-oo-old"), RunOutcome::Failed);
    host.shutdown().await;
    drop(host);

    let host = open_host(&dir).await;
    until("the restored watcher saved where it starts", || {
        saved_seq(&host, &lane).is_some()
    })
    .await;
    run(&host, &lane, &RunId::new("run-oo-done"));
    let failed = RunId::new("run-oo-failed");
    run_ending(&host, &lane, &failed, RunOutcome::Failed);
    until("the failure wakes the launcher", || {
        !completion_wakes(&host, &launcher).is_empty()
    })
    .await;
    // Run ends are decided in order, so a wake for the completed run would already be here.
    assert_eq!(
        completion_wakes(&host, &launcher),
        vec![format!("local-complete:{CORRELATION}:{failed}")]
    );
    host.shutdown().await;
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
        true,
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
    host.inner.mesh.remote_dispatch().shutdown();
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
        true,
        None,
    );
    // The lane waits on a remote worker's result.
    host.inner
        .mesh
        .remote_dispatch()
        .await_result(&host, "corr-ow-worker", &lane, None);
    let only = RunId::new("run-ow-only");
    run(&host, &lane, &only);
    until("run end held for the worker", || {
        held_run(&host, &lane).as_ref() == Some(&only)
    })
    .await;
    assert!(completion_wakes(&host, &launcher).is_empty());

    // The worker's wait runs out (its machine gone): nothing is appended to the lane's log.
    host.inner
        .mesh
        .remote_dispatch()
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

fn last_seq(host: &Host, tid: &ThreadId) -> u64 {
    host.inner.store.last_seq(tid).unwrap_or(0)
}

/// Stands in for a line that reaches the thread after a run end (a result's wake input).
fn later_line(host: &Host, tid: &ThreadId) {
    host.append(tid, vec![LogEvent::GoalUpdated(GoalUpdated { goal: None })])
        .unwrap();
}

#[tokio::test]
async fn a_watcher_behind_the_log_holds_a_run_end_that_still_awaited_a_launch_result() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(&dir).await;
    let launcher = thread(&host, &dir, "launcher");
    let lane = thread(&host, &dir, "lane");
    bind(&host, &launcher, &lane);
    let start = last_seq(&host, &lane);

    // Everything happens before the watcher reads it (lag, or a host that was down): the lane
    // waits on a worker, its turn ends, the worker's result arrives and settles the wait, and
    // the lane's next turn ends.
    host.inner
        .mesh
        .remote_dispatch()
        .await_result(&host, "corr-ow-launch", &lane, None);
    let first = RunId::new("run-ow-await-1");
    run(&host, &lane, &first);
    later_line(&host, &lane);
    host.inner
        .mesh
        .remote_dispatch()
        .settle_awaited(&host, "corr-ow-launch");
    let second = RunId::new("run-ow-await-2");
    run(&host, &lane, &second);

    spawn_local_completion_watcher(
        host.clone(),
        lane.clone(),
        launcher.clone(),
        CORRELATION.into(),
        true,
        Some(start),
    );
    until("the lane's last run end sent", || {
        !completion_wakes(&host, &launcher).is_empty()
    })
    .await;
    // Run ends are decided in order, so a wake for the first would already be here.
    assert_eq!(
        completion_wakes(&host, &launcher),
        vec![format!("local-complete:{CORRELATION}:{second}")]
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_watcher_behind_the_log_settles_every_run_that_reported_itself() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(&dir).await;
    let launcher = thread(&host, &dir, "launcher");
    let lane = thread(&host, &dir, "lane");
    bind(&host, &launcher, &lane);
    let start = last_seq(&host, &lane);

    // Two runs each deliver their own terminal report before the watcher reads either end; a
    // third, unreported run follows.
    let first = RunId::new("run-ow-rpt-1");
    let second = RunId::new("run-ow-rpt-2");
    let third = RunId::new("run-ow-rpt-3");
    for reported in [&first, &second] {
        host.inner
            .mesh
            .remote_dispatch()
            .record_terminal_report(&lane, reported);
        run(&host, &lane, reported);
        later_line(&host, &lane);
    }
    run(&host, &lane, &third);

    spawn_local_completion_watcher(
        host.clone(),
        lane.clone(),
        launcher.clone(),
        CORRELATION.into(),
        true,
        Some(start),
    );
    until("the unreported run end sent", || {
        !completion_wakes(&host, &launcher).is_empty()
    })
    .await;
    assert_eq!(
        completion_wakes(&host, &launcher),
        vec![format!("local-complete:{CORRELATION}:{third}")]
    );
    host.shutdown().await;
}

fn run_finished_seq(host: &Host, tid: &ThreadId, run_id: &RunId) -> u64 {
    host.inner
        .store
        .read_after(tid, 0)
        .unwrap()
        .into_iter()
        .find_map(|line| match line.event {
            LogEvent::RunFinished(finished) if &finished.run_id == run_id => Some(line.seq),
            _ => None,
        })
        .expect("RunFinished line present")
}

/// Audit #6 P1-4: a permanently refused wake (`Reason::NotAllowed`, non-passing) must be
/// quarantined (attempted once, never spinning at 10 Hz) and must not freeze `completion_seq`
/// forever, allowing subsequent completions to deliver and advance `completion_seq`.
#[tokio::test]
async fn permanent_wake_refusal_does_not_spin_or_freeze_completion_seq() {
    use super::super::completion::set_local_wake_test_hook;
    use crate::api::{Reason, Refusal};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let host = open_host(&dir).await;
    let launcher = thread(&host, &dir, "launcher");
    let lane = thread(&host, &dir, "lane");
    bind(&host, &launcher, &lane);
    let start = last_seq(&host, &lane);

    let refused_run = RunId::new("run-p14-refused");
    run_ending(&host, &lane, &refused_run, RunOutcome::Failed);
    let seq_refused = run_finished_seq(&host, &lane, &refused_run);

    let normal = RunId::new("run-p14-normal");
    run(&host, &lane, &normal);
    let seq_normal = run_finished_seq(&host, &lane, &normal);

    let refused_attempts = Arc::new(AtomicUsize::new(0));
    let refused_attempts_hook = Arc::clone(&refused_attempts);
    let refused_key = format!("local-complete:{CORRELATION}:{refused_run}");
    let lane_id = lane.clone();
    let _hook = set_local_wake_test_hook(
        lane.clone(),
        Arc::new(move |tid, key| {
            if tid == &lane_id && key == refused_key {
                refused_attempts_hook.fetch_add(1, Ordering::SeqCst);
                return Some(Refusal::new(Reason::NotAllowed, "permanently refused"));
            }
            None
        }),
    );

    spawn_local_completion_watcher(
        host.clone(),
        lane.clone(),
        launcher.clone(),
        CORRELATION.into(),
        true,
        Some(start),
    );

    until(
        "normal completion delivered after permanent refusal",
        || {
            completion_wakes(&host, &launcher)
                .iter()
                .any(|id| id == &format!("local-complete:{CORRELATION}:{normal}"))
        },
    )
    .await;
    until(
        "completion_seq advances past permanently refused entry",
        || saved_seq(&host, &lane).is_some_and(|seq| seq >= seq_normal),
    )
    .await;
    assert!(
        saved_seq(&host, &lane).unwrap() >= seq_refused,
        "completion_seq must not stay frozen before the permanently refused entry"
    );
    assert_eq!(
        refused_attempts.load(Ordering::SeqCst),
        1,
        "permanently refused wake must be quarantined after one attempt (no spin)"
    );
    host.shutdown().await;
}

/// Audit #6 P1-4: a held completion that hits a permanent refusal must clear `gate.held`
/// after one attempt (no 10 Hz `HELD_RECHECK` spin) and settle `awaited_results`.
#[tokio::test]
async fn held_completion_permanent_refusal_clears_held_and_settles_awaited() {
    use super::super::completion::set_local_wake_test_hook;
    use crate::api::{Reason, Refusal};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let host = open_host(&dir).await;
    let launcher = thread(&host, &dir, "launcher");
    let lane = thread(&host, &dir, "lane");
    bind(&host, &launcher, &lane);
    host.inner
        .mesh
        .remote_dispatch()
        .await_result(&host, CORRELATION, &launcher, Some(&lane));

    let held_run_id = RunId::new("run-p14-held-refused");
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_hook = Arc::clone(&attempts);
    let refused_key = format!("local-complete:{CORRELATION}:{held_run_id}");
    let lane_id = lane.clone();
    let _hook = set_local_wake_test_hook(
        lane.clone(),
        Arc::new(move |tid, key| {
            if tid == &lane_id && key == refused_key {
                attempts_hook.fetch_add(1, Ordering::SeqCst);
                return Some(Refusal::new(Reason::NotAllowed, "permanently refused"));
            }
            None
        }),
    );

    spawn_local_completion_watcher(
        host.clone(),
        lane.clone(),
        launcher.clone(),
        CORRELATION.into(),
        true,
        None,
    );

    goal(&host, &lane, ProviderGoalStatus::Active);
    run(&host, &lane, &held_run_id);
    until("run held while goal active", || {
        held_run(&host, &lane).as_ref() == Some(&held_run_id)
    })
    .await;

    goal(&host, &lane, ProviderGoalStatus::Complete);
    until("permanently refused held completion cleared", || {
        held_run(&host, &lane).is_none()
    })
    .await;
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        1,
        "permanently refused held completion must not spin-retry"
    );
    assert!(
        !host
            .inner
            .mesh
            .remote_dispatch()
            .awaits_results(&host, &launcher, None),
        "permanently refused completion must settle awaited_results"
    );
    host.shutdown().await;
}

/// Audit #6 P1-4 + Phase A P0-2: a transient refusal (`Reason::RestartRequired` / fenced)
/// must back off instead of spinning, must NOT lose `last_seq` or `seen_runs`, and must
/// deliver the exact wake and advance `completion_seq` once the transient refusal clears.
#[tokio::test]
async fn transient_wake_refusal_backs_off_and_delivers_after_recovery() {
    use super::super::completion::set_local_wake_test_hook;
    use crate::api::{Reason, Refusal};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let host = open_host(&dir).await;
    let launcher = thread(&host, &dir, "launcher");
    let lane = thread(&host, &dir, "lane");
    bind(&host, &launcher, &lane);
    let start = last_seq(&host, &lane);

    let transient_run = RunId::new("run-p14-transient");
    run(&host, &lane, &transient_run);
    let seq_transient = run_finished_seq(&host, &lane, &transient_run);

    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_hook = Arc::clone(&attempts);
    let target_key = format!("local-complete:{CORRELATION}:{transient_run}");
    let lane_id = lane.clone();
    let _hook = set_local_wake_test_hook(
        lane.clone(),
        Arc::new(move |tid, key| {
            if tid == &lane_id && key == target_key {
                let n = attempts_hook.fetch_add(1, Ordering::SeqCst);
                if n < 2 {
                    return Some(Refusal::passing(Reason::RestartRequired, "fenced"));
                }
            }
            None
        }),
    );

    let started_at = Instant::now();
    spawn_local_completion_watcher(
        host.clone(),
        lane.clone(),
        launcher.clone(),
        CORRELATION.into(),
        true,
        Some(start),
    );

    until("transiently refused wake delivered after recovery", || {
        completion_wakes(&host, &launcher)
            .iter()
            .any(|id| id == &format!("local-complete:{CORRELATION}:{transient_run}"))
    })
    .await;
    until("completion_seq advances after transient recovery", || {
        saved_seq(&host, &lane).is_some_and(|seq| seq >= seq_transient)
    })
    .await;
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
    assert!(
        started_at.elapsed() >= Duration::from_millis(1_100),
        "expected exponential backoff (250ms + 1s >= 1.1s), elapsed {:?}",
        started_at.elapsed()
    );
    host.shutdown().await;
}

/// Phase C P1-1 regression: if a held completion hits a transient refusal (arming
/// `held_retry_at`) and is then settled/cleared externally before the retry fires, the
/// watcher must disarm `held_retry_at` instead of busy-spinning at `Duration::ZERO`, and
/// subsequent run completions must still deliver normally.
#[tokio::test]
async fn held_completion_transient_refusal_disarms_retry_when_settled_externally() {
    use super::super::completion::set_local_wake_test_hook;
    use crate::api::{Reason, Refusal};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let host = open_host(&dir).await;
    let launcher = thread(&host, &dir, "launcher");
    let lane = thread(&host, &dir, "lane");
    bind(&host, &launcher, &lane);

    let held_run_id = RunId::new("run-p11-held-transient");
    let next_run_id = RunId::new("run-p11-next");
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_hook = Arc::clone(&attempts);
    let held_key = format!("local-complete:{CORRELATION}:{held_run_id}");
    let lane_id = lane.clone();
    let _hook = set_local_wake_test_hook(
        lane.clone(),
        Arc::new(move |tid, key| {
            if tid == &lane_id && key == held_key {
                attempts_hook.fetch_add(1, Ordering::SeqCst);
                return Some(Refusal::passing(Reason::RestartRequired, "fenced"));
            }
            None
        }),
    );

    spawn_local_completion_watcher(
        host.clone(),
        lane.clone(),
        launcher.clone(),
        CORRELATION.into(),
        true,
        None,
    );

    goal(&host, &lane, ProviderGoalStatus::Active);
    run(&host, &lane, &held_run_id);
    until("run held while goal active", || {
        held_run(&host, &lane).as_ref() == Some(&held_run_id)
    })
    .await;

    // Release the goal so the held completion attempts delivery and hits the transient refusal,
    // arming `held_retry_at` (250 ms).
    goal(&host, &lane, ProviderGoalStatus::Complete);
    until("held completion hit transient refusal once", || {
        attempts.load(Ordering::SeqCst) == 1
    })
    .await;

    // Externally settle the held completion (as `origin.report` / `thread.report_result` does)
    // before the retry deadline fires.
    host.inner
        .mesh
        .remote_dispatch()
        .record_terminal_report(&lane, &held_run_id);
    assert!(held_run(&host, &lane).is_none());

    // Wait past the 250 ms backoff window so `held_retry_at` expires while `due_held_completion`
    // returns `None`, then confirm no retry storm occurred and a new completion delivers cleanly.
    // discipline-allow: test-fixed-sleep waits past the 250 ms held_retry_at backoff deadline
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(attempts.load(Ordering::SeqCst), 1);

    run(&host, &lane, &next_run_id);
    let next_seq = run_finished_seq(&host, &lane, &next_run_id);
    until(
        "subsequent run completion delivers after disarmed held retry",
        || {
            completion_wakes(&host, &launcher)
                .iter()
                .any(|id| id == &format!("local-complete:{CORRELATION}:{next_run_id}"))
        },
    )
    .await;
    until("completion_seq advances past subsequent run", || {
        saved_seq(&host, &lane).is_some_and(|seq| seq >= next_seq)
    })
    .await;
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    host.shutdown().await;
}

/// A launched thread nobody views holds no live ring and no warm slot, and its questions, failed
/// preparations and run ends still wake the launcher.
#[tokio::test]
async fn an_unviewed_launch_holds_no_live_ring_and_still_wakes_its_launcher() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(&dir).await;
    let launcher = thread(&host, &dir, "launcher");
    let lanes: Vec<_> = (0..40).map(|_| thread(&host, &dir, "lane")).collect();
    for lane in &lanes {
        bind(&host, &launcher, lane);
        let (host, lane, to) = (host.clone(), lane.clone(), launcher.clone());
        spawn_local_completion_watcher(host, lane, to, CORRELATION.into(), true, None);
    }
    host.sweep_live();
    assert_eq!(
        host.live_residency().hot_entries,
        0,
        "{:?}",
        host.live_residency()
    );
    let lane = lanes.last().unwrap();
    assert!(!host.holds_warm_slot(lane));

    let wakes = |prefix: &str| {
        let lines = host.inner.store.read_after(&launcher, 0).unwrap();
        let key = |l: &goat2_contracts::LogLine| match &l.event {
            LogEvent::InputAccepted(input) => input.client_request_id.starts_with(prefix),
            _ => false,
        };
        lines.iter().filter(|l| key(l)).count()
    };
    let mut item = crate::engine::fake::assistant_item(lane, &"prep".into(), "turn", "");
    item.body = serde_json::from_value(serde_json::json!({
        "type": "workspace_preparation", "error": "no space", "canRetry": true, "log": null
    }))
    .unwrap();
    let failed = goat2_contracts::ItemCompleted::new("run-prep".into(), item, None);
    host.append(lane, vec![LogEvent::ItemCompleted(Box::new(failed))])
        .unwrap();
    until("the failed preparation wakes", || {
        wakes("local-preparation:") == 1
    })
    .await;
    run(&host, lane, &RunId::new("run-unviewed"));
    until("the run end wakes", || wakes("local-complete:") == 1).await;
    assert!(!host.has_live_entry(lane));

    // More lines at once than the watcher's channel holds: it reads them from the log.
    let text = |n| {
        let id = format!("t{n}").as_str().into();
        crate::engine::fake::assistant_item(lane, &id, "turn", "")
    };
    let done = |n| goat2_contracts::ItemCompleted::new("run-burst".into(), text(n), None);
    let burst = (0..100).map(|n| LogEvent::ItemCompleted(Box::new(done(n))));
    host.append(lane, burst.collect()).unwrap();
    run(&host, lane, &RunId::new("run-burst"));
    until("the run end after a burst wakes", || {
        wakes("local-complete:") == 2
    })
    .await;

    // The watchers of a deleted thread end.
    use tokio::sync::broadcast::error::RecvError;
    let mut rx = host.inner.mesh.remote_dispatch().lines.watch(&lanes[0]);
    host.delete_thread_hard(&lanes[0]).await.unwrap();
    let ended = async { while !matches!(rx.recv().await, Err(RecvError::Closed)) {} };
    let ended = tokio::time::timeout(Duration::from_secs(10), ended).await;
    ended.expect("the channel of a deleted thread is open");
    host.shutdown().await;
}
