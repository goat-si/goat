use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use goat2_contracts::{
    GoalUpdated, LogEvent, ModelSelection, ProviderGoal, ProviderGoalStatus, ProviderInstanceId,
    QuietHoursSettings, RunId, RunStarted, RuntimeMode, ThreadKind,
};
use goat2_host_ports::scheduled_tasks::{
    CreateTaskRequest, LastRunRecord, LastRunStatus, StoredNotificationPolicy, StoredSchedule,
};

use super::stewardship::*;
use super::store::{ProactiveStore, StewardshipCauseState, StewardshipConfig};
use crate::core::commands::{NewThread, create_thread, engine_config};
use crate::core::{Host, HostOptions};
use crate::stall::StallRecorder;

async fn open_stewardship_host(dir: &Path) -> Host {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let mut opts = HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.bot_runtime = Some(crate::BotService::FACTORY);
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host
}

fn seed_thread(host: &Host, kind: ThreadKind, title: &str) -> goat2_contracts::ThreadId {
    let selection = ModelSelection {
        instance_id: ProviderInstanceId::new("codex"),
        model: "gpt-5".into(),
        options: None,
    };
    let card = create_thread(
        host,
        None,
        NewThread {
            title: title.into(),
            kind,
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine_config(&selection, RuntimeMode::FullAccess, "/tmp".into()),
            project_id: None,
        },
    )
    .unwrap();
    card.id
}

fn seed_failing_routine(host: &Host, title: &str, consecutive_failures: usize) -> String {
    let task = host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "proj_steward".into(),
            title: title.into(),
            prompt: "check health".into(),
            enabled: true,
            bound_thread_id: None,
            fresh_session: false,
            schedule: StoredSchedule::Interval {
                every_ms: 60 * 60 * 1_000,
            },
            notification_policy: StoredNotificationPolicy::AllRuns,
            webhook_secret: None,
            webhook_signature_secret_ref: None,
            creator_model_selection: None,
            creator_runtime_mode: None,
            creator_cwd: None,
            creator_project_id: None,
            gate_script: None,
            gate_timeout_ms: None,
            webhook_routing: None,
            starts_at_ms: None,
            expires_at_ms: None,
        })
        .unwrap();
    let store = host.scheduled_tasks().store();
    let mut guard = store.lock().unwrap();
    let mut rec = guard.get_task(&task.scheduled_task_id).unwrap().unwrap();
    rec.last_run_status = LastRunStatus::Failed;
    rec.last_run_error = Some("upstream timeout".into());
    rec.last_run_at_ms = Some(10_000);
    rec.recent_runs = (0..consecutive_failures)
        .map(|i| LastRunRecord {
            firing_id: format!("f_fail_{i}"),
            run_id: Some(format!("run_fail_{i}")),
            thread_id: None,
            status: "failed".into(),
            dispatch_status: "accepted".into(),
            requested_at: "2027-01-03T10:00:00Z".into(),
            dispatched_at: Some("2027-01-03T10:00:01Z".into()),
            completed_at: Some("2027-01-03T10:00:05Z".into()),
            error: Some("upstream timeout".into()),
            notification_suppressed: None,
            nothing_to_do: None,
        })
        .collect();
    guard.update_task(&rec).unwrap();
    task.scheduled_task_id
}

#[tokio::test]
async fn stewardship_is_opt_in_deduplicates_per_cause_and_auto_closes_on_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_stewardship_host(dir.path()).await;
    let store = ProactiveStore::open(dir.path()).unwrap();

    // Seed all 3 causes: repeatedly failing routine, stalled worker subagent, and idle goal.
    let task_id = seed_failing_routine(&host, "Nightly Sync", 3);

    let worker_id = seed_thread(&host, ThreadKind::Worker, "Slow Worker");
    host.append(
        &worker_id,
        vec![LogEvent::RunStarted(RunStarted {
            run_id: RunId::new("run_worker_1"),
            input_ids: Vec::new(),
            generation: 1,
            engine_ref: None,
        })],
    )
    .unwrap();

    let goal_id = seed_thread(&host, ThreadKind::User, "Quarterly Refactor");
    host.append(
        &goal_id,
        vec![LogEvent::GoalUpdated(GoalUpdated {
            goal: Some(ProviderGoal {
                objective: "Migrate all storage adapters".into(),
                status: ProviderGoalStatus::Active,
                tokens_used: None,
                token_budget: None,
                time_used_seconds: None,
                checks: None,
                last_check: Some("2027-01-01T00:00:00Z".into()),
            }),
        })],
    )
    .unwrap();

    let now = DateTime::parse_from_rfc3339("2027-01-03T12:00:00Z")
        .unwrap()
        .timestamp_millis();

    // Default opt-in is OFF: sweep does nothing and opens zero cards.
    let off_report = run_stewardship_sweep_at(&host, &store, now).unwrap();
    assert!(!off_report.ran);
    assert_eq!(store.list_briefings(20).unwrap().len(), 0);

    // Enable stewardship opt-in.
    store
        .set_stewardship_config(
            &StewardshipConfig {
                enabled: true,
                failing_routine_min_consecutive: 3,
                stalled_subagent_ms: 60_000,
                idle_goal_ms: 60_000,
                sweep_interval_ms: 60_000,
            },
            now,
        )
        .unwrap();

    // First sweep opens 1 deduplicated owner card per cause (3 total, 0 tokens).
    let first = run_stewardship_sweep_at(&host, &store, now).unwrap();
    assert!(first.ran);
    assert_eq!(first.findings, 3);
    assert_eq!(first.cards_opened, 3);
    assert_eq!(store.list_briefings(20).unwrap().len(), 3);

    // Repeated sweep with unchanged causes emits ZERO duplicate cards.
    let second = run_stewardship_sweep_at(&host, &store, now + 120_000).unwrap();
    assert_eq!(second.findings, 3);
    assert_eq!(second.cards_opened, 0);
    assert_eq!(store.list_briefings(20).unwrap().len(), 3);

    // Recover the failing routine: `recent_runs` is newest-first (index 0 = newest).
    {
        let sched_store = host.scheduled_tasks().store();
        let mut guard = sched_store.lock().unwrap();
        let mut rec = guard.get_task(&task_id).unwrap().unwrap();
        rec.last_run_status = LastRunStatus::Succeeded;
        rec.recent_runs.insert(
            0,
            LastRunRecord {
                firing_id: "f_ok".into(),
                run_id: Some("run_ok".into()),
                thread_id: None,
                status: "completed".into(),
                dispatch_status: "accepted".into(),
                requested_at: "2027-01-03T12:01:00Z".into(),
                dispatched_at: Some("2027-01-03T12:01:01Z".into()),
                completed_at: Some("2027-01-03T12:01:05Z".into()),
                error: None,
                notification_suppressed: None,
                nothing_to_do: None,
            },
        );
        guard.update_task(&rec).unwrap();
    }
    host.append(
        &goal_id,
        vec![LogEvent::GoalUpdated(GoalUpdated {
            goal: Some(ProviderGoal {
                objective: "Migrate all storage adapters".into(),
                status: ProviderGoalStatus::Complete,
                tokens_used: None,
                token_budget: None,
                time_used_seconds: None,
                checks: None,
                last_check: Some("2027-01-03T12:05:00Z".into()),
            }),
        })],
    )
    .unwrap();

    // Recovery sweep auto-closes the 2 recovered owner cards, leaving only the stalled subagent.
    let third = run_stewardship_sweep_at(&host, &store, now + 240_000).unwrap();
    assert_eq!(third.cards_auto_closed, 2);
    assert_eq!(store.list_briefings(20).unwrap().len(), 1);
    let causes = store.list_stewardship_causes().unwrap();
    let routine_row = causes
        .iter()
        .find(|c| c.cause_key == format!("stewardship:failing_routine:{task_id}"))
        .unwrap();
    assert_eq!(routine_row.state, StewardshipCauseState::Recovered);
}

#[tokio::test]
async fn stewardship_holds_cards_during_quiet_hours_and_surfaces_after() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_stewardship_host(dir.path()).await;
    let store = ProactiveStore::open(dir.path()).unwrap();

    let _task_id = seed_failing_routine(&host, "Overnight Backup", 3);
    store
        .set_stewardship_config(
            &StewardshipConfig {
                enabled: true,
                failing_routine_min_consecutive: 3,
                ..Default::default()
            },
            1_000,
        )
        .unwrap();

    // Configure night quiet hours 22:00 - 07:00 UTC.
    host.settings_store()
        .update(|s| {
            s.notifications.quiet_hours = Some(QuietHoursSettings {
                enabled: true,
                start: "22:00".into(),
                end: "07:00".into(),
                timezone: Some("UTC".into()),
            });
        })
        .unwrap();

    let night_ms = DateTime::parse_from_rfc3339("2027-01-03T23:30:00Z")
        .unwrap()
        .timestamp_millis();
    let night_report = run_stewardship_sweep_at(&host, &store, night_ms).unwrap();
    assert!(night_report.deferred_quiet_hours);
    assert_eq!(night_report.cards_opened, 0);
    assert_eq!(store.list_briefings(10).unwrap().len(), 0);
    let deferred_causes = store.list_stewardship_causes().unwrap();
    assert_eq!(deferred_causes.len(), 1);
    assert_eq!(deferred_causes[0].state, StewardshipCauseState::Deferred);

    // Once quiet hours end (08:00 UTC), the still-active cause surfaces 1 deduplicated owner card.
    let morning_ms: i64 = DateTime::<Utc>::from_timestamp_millis(night_ms)
        .unwrap()
        .timestamp_millis()
        + 9 * 3_600_000;
    let morning_report = run_stewardship_sweep_at(&host, &store, morning_ms).unwrap();
    assert!(!morning_report.deferred_quiet_hours);
    assert_eq!(morning_report.cards_opened, 1);
    assert_eq!(store.list_briefings(10).unwrap().len(), 1);
}

#[tokio::test]
async fn recent_runs_newest_first_ordering_and_partial_probe_preserve_active_cards() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_stewardship_host(dir.path()).await;
    let store = ProactiveStore::open(dir.path()).unwrap();

    let task_id = seed_failing_routine(&host, "Ordered Streak", 3);
    {
        let sched_store = host.scheduled_tasks().store();
        let guard = sched_store.lock().unwrap();
        let mut rec = guard.get_task(&task_id).unwrap().unwrap();
        // Newest-first: 3 failures followed by an older completion => 3 consecutive failures.
        rec.recent_runs.push(LastRunRecord {
            firing_id: "f_old_ok".into(),
            run_id: Some("run_old_ok".into()),
            thread_id: None,
            status: "completed".into(),
            dispatch_status: "accepted".into(),
            requested_at: "2027-01-03T08:00:00Z".into(),
            dispatched_at: None,
            completed_at: None,
            error: None,
            notification_suppressed: None,
            nothing_to_do: None,
        });
        assert_eq!(trailing_routine_failures(&rec), 3);
        // Inserting a newest completion at index 0 immediately resets consecutive failures to 0.
        rec.recent_runs.insert(
            0,
            LastRunRecord {
                firing_id: "f_new_ok".into(),
                run_id: Some("run_new_ok".into()),
                thread_id: None,
                status: "completed".into(),
                dispatch_status: "accepted".into(),
                requested_at: "2027-01-03T13:00:00Z".into(),
                dispatched_at: None,
                completed_at: None,
                error: None,
                notification_suppressed: None,
                nothing_to_do: None,
            },
        );
        assert_eq!(trailing_routine_failures(&rec), 0);
    }

    // Open a stewardship card, then corrupt a task row in scheduled-tasks.sqlite so strict scan fails.
    store
        .set_stewardship_config(
            &StewardshipConfig {
                enabled: true,
                failing_routine_min_consecutive: 3,
                ..Default::default()
            },
            1_000,
        )
        .unwrap();
    let now = DateTime::parse_from_rfc3339("2027-01-03T12:00:00Z")
        .unwrap()
        .timestamp_millis();
    assert_eq!(
        run_stewardship_sweep_at(&host, &store, now)
            .unwrap()
            .cards_opened,
        1
    );

    let db_path = dir
        .path()
        .join(goat2_host_ports::scheduled_tasks::SCHEDULED_TASKS_DB_FILE);
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    conn.execute(
        "UPDATE scheduled_tasks SET schedule_json = '{corrupt' WHERE id = ?1",
        rusqlite::params![task_id],
    )
    .unwrap();
    drop(conn);

    // Partial probe failure MUST NOT falsely auto-close the open owner card.
    let after_corrupt = run_stewardship_sweep_at(&host, &store, now + 60_000).unwrap();
    assert_eq!(after_corrupt.cards_auto_closed, 0);
    assert_eq!(store.list_briefings(10).unwrap().len(), 1);
}
