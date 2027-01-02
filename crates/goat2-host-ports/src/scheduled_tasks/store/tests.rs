use super::super::timing::StoredTiming;
use super::super::{LastRunStatus, StoredNotificationPolicy, WebhookDeliveryRecord};
use super::*;

fn sample_due_task(id: &str, due_at_ms: i64) -> TaskRecord {
    TaskRecord {
        id: id.to_owned(),
        project_id: "proj_1".to_owned(),
        title: format!("Task {id}"),
        prompt: "Ping".to_owned(),
        enabled: true,
        bound_thread_id: None,
        fresh_session: false,
        schedule: StoredSchedule::Interval { every_ms: 60_000 },
        notification_policy: StoredNotificationPolicy::AllRuns,
        next_run_at_ms: Some(due_at_ms),
        last_run_status: LastRunStatus::Never,
        last_run: None,
        recent_runs: Vec::new(),
        last_run_error: None,
        run_count: 0,
        last_run_at_ms: None,
        webhook_token: None,
        webhook_secret_digest: None,
        webhook_signature_secret_ref: None,
        creator_model_selection: None,
        creator_runtime_mode: None,
        creator_cwd: None,
        creator_project_id: None,
        gate_script: None,
        gate_timeout_ms: None,
        timing: StoredTiming::default(),
        created_at_ms: due_at_ms - 60_000,
        updated_at_ms: due_at_ms - 60_000,
        starts_at_ms: None,
        expires_at_ms: None,
    }
}

#[test]
fn frozen_hub_routine_keeps_its_due_time() {
    let mut store = ScheduleStore::open_in_memory().unwrap();
    let now = 1_796_153_400_000_i64;
    for id in ["frozen", "local"] {
        store.insert_task(&sample_due_task(id, now)).unwrap();
    }
    let fired = store.claim_due_tasks_if(now, |t| t.id != "frozen").unwrap();
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].id, "local");
    assert_eq!(
        store.get_task("frozen").unwrap().unwrap().next_run_at_ms,
        Some(now)
    );
    assert_eq!(store.claim_due_tasks(now).unwrap()[0].id, "frozen");
}

#[test]
fn claim_due_tasks_quarantines_corrupt_rows_without_starving_healthy_due_tasks() {
    let mut store = ScheduleStore::open_in_memory().unwrap();
    let t0 = 1_796_153_400_000_i64;

    store
        .insert_task(&sample_due_task("sched_corrupt_schedule", t0))
        .unwrap();
    store
        .insert_task(&sample_due_task("sched_corrupt_timing", t0 + 100))
        .unwrap();
    store
        .insert_task(&sample_due_task("sched_corrupt_recent", t0 + 200))
        .unwrap();
    store
        .insert_task(&sample_due_task("sched_healthy", t0 + 300))
        .unwrap();

    // Corrupt JSON columns directly in SQLite.
    store
        .conn
        .execute(
            "UPDATE scheduled_tasks SET schedule_json = '{not valid json' WHERE id = 'sched_corrupt_schedule'",
            [],
        )
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE scheduled_tasks SET timing_json = '{\"bad\":' WHERE id = 'sched_corrupt_timing'",
            [],
        )
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE scheduled_tasks SET recent_runs_json = '[broken' WHERE id = 'sched_corrupt_recent'",
            [],
        )
        .unwrap();

    let now_ms = t0 + 1_000;
    let claimed = store
        .claim_due_tasks(now_ms)
        .expect("corrupt rows must be quarantined instead of aborting claim_due_tasks");

    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].id, "sched_healthy");
    assert_eq!(claimed[0].next_run_at_ms, Some(now_ms + 60_000));

    // Corrupt rows must be quarantined so earliest_next_run_ms advances to the healthy task's next run.
    assert_eq!(store.earliest_next_run_ms().unwrap(), Some(now_ms + 60_000));

    for corrupt_id in [
        "sched_corrupt_schedule",
        "sched_corrupt_timing",
        "sched_corrupt_recent",
    ] {
        let (enabled, next_run, status, err): (i64, Option<i64>, String, Option<String>) =
            store
                .conn
                .query_row(
                    "SELECT enabled, next_run_at_ms, last_run_status, last_run_error FROM scheduled_tasks WHERE id = ?1",
                    params![corrupt_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .unwrap();
        assert_eq!(enabled, 0, "{corrupt_id} should be disabled");
        assert_eq!(
            next_run, None,
            "{corrupt_id} should have next_run_at_ms = NULL"
        );
        assert_eq!(status, "failed", "{corrupt_id} should record failed status");
        assert!(
            err.as_deref().is_some_and(|e| e.contains("corrupt")),
            "{corrupt_id} should record quarantine error, got {err:?}"
        );
    }
}

#[test]
fn readable_listing_skips_a_corrupt_row_that_fails_the_full_listing() {
    let mut store = ScheduleStore::open_in_memory().unwrap();
    let t0 = 1_796_153_400_000_i64;
    store
        .insert_task(&sample_due_task("sched_corrupt", t0))
        .unwrap();
    store
        .insert_task(&sample_due_task("sched_ok", t0 + 1))
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE scheduled_tasks SET schedule_json = '{not valid json' WHERE id = 'sched_corrupt'",
            [],
        )
        .unwrap();
    assert!(store.list_tasks(None).is_err());
    let ids: Vec<_> = store
        .list_readable_tasks()
        .unwrap()
        .into_iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(ids, vec!["sched_ok".to_owned()]);
}

#[test]
fn a_manually_queued_mcp_event_run_is_claimed_once_and_leaves_no_timer() {
    let mut store = ScheduleStore::open_in_memory().unwrap();
    let t0 = 1_796_153_400_000_i64;
    let mut task = sample_due_task("sched_mcp", t0);
    task.schedule = StoredSchedule::McpEvent {
        server: "github".into(),
        event_kind: super::super::StoredMcpEventKind::Notification,
        filter: None,
    };
    task.next_run_at_ms = None;
    store.insert_task(&task).unwrap();
    assert!(store.claim_due_tasks(t0).unwrap().is_empty());
    // What `goat2 schedule run` does.
    assert!(store.schedule_immediate_run("sched_mcp", t0).unwrap());
    let claimed = store.claim_due_tasks(t0 + 1_000).unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].next_run_at_ms, None);
    assert_eq!(
        store.get_task("sched_mcp").unwrap().unwrap().next_run_at_ms,
        None
    );
    assert!(store.claim_due_tasks(t0 + 2_000).unwrap().is_empty());
}

#[test]
fn webhook_routing_column_is_added_to_an_older_database() {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut store = ScheduleStore::open(dir.path()).unwrap();
        store.insert_task(&sample_due_task("old", 0)).unwrap();
    }
    {
        // A database from before B-06 has no webhook_routing_json column.
        let conn = Connection::open(dir.path().join(SCHEDULED_TASKS_DB_FILE)).unwrap();
        conn.execute_batch("ALTER TABLE scheduled_tasks DROP COLUMN webhook_routing_json;")
            .unwrap();
    }
    let mut store = ScheduleStore::open(dir.path()).unwrap();
    assert_eq!(store.webhook_routing("old").unwrap(), None);
    let routing = super::super::StoredWebhookRouting {
        delivery_mode: super::super::StoredWebhookDeliveryMode::Post,
        ..Default::default()
    };
    store.set_webhook_routing("old", Some(&routing)).unwrap();
    assert_eq!(store.webhook_routing("old").unwrap(), Some(routing));
    store
        .set_webhook_routing("old", Some(&Default::default()))
        .unwrap();
    assert_eq!(
        store.webhook_routing("old").unwrap(),
        None,
        "default stores NULL"
    );
    assert!(matches!(
        store.set_webhook_routing("missing", None),
        Err(ScheduleError::NotFound(_))
    ));
}

#[test]
fn task_and_routing_are_written_together_or_not_at_all() {
    let mut store = ScheduleStore::open_in_memory().unwrap();
    let task = sample_due_task("t1", 0);
    let routing = super::super::StoredWebhookRouting {
        delivery_mode: super::super::StoredWebhookDeliveryMode::Post,
        ..Default::default()
    };
    store
        .write_task_with_routing(&task, true, Some(Some(&routing)))
        .unwrap();
    assert_eq!(store.webhook_routing("t1").unwrap(), Some(routing.clone()));
    // A second insert of the same id fails and leaves the first write intact.
    let err = store.write_task_with_routing(&task, true, Some(None));
    assert!(err.is_err());
    assert_eq!(store.webhook_routing("t1").unwrap(), Some(routing));
    // An update of a missing task changes nothing and reports the failure.
    let missing = sample_due_task("ghost", 0);
    assert!(
        store
            .write_task_with_routing(&missing, false, Some(None))
            .is_err()
    );
    assert!(store.get_task("ghost").unwrap().is_none());
}

#[test]
fn begin_webhook_post_claims_a_pending_admission_once() {
    let mut store = ScheduleStore::open_in_memory().unwrap();
    store.insert_task(&sample_due_task("t1", 0)).unwrap();
    let record = WebhookDeliveryRecord {
        id: "whdel-1".into(),
        task_id: "t1".into(),
        received_at_ms: 0,
        method: "POST".into(),
        content_type: None,
        body_bytes: 2,
        outcome: "pending".into(),
        signature_verified: true,
        pending_window: Some(true),
        firing_accepted: Some(false),
        missing_fields: Vec::new(),
        error: None,
        request: None,
    };
    let (state, _) = store.intake_webhook(&record).unwrap();
    assert_eq!(state, "pending");
    assert!(
        !store
            .begin_webhook_post("whdel-1", "other-task", 1)
            .unwrap()
    );
    assert!(store.begin_webhook_post("whdel-1", "t1", 1).unwrap());
    assert!(!store.begin_webhook_post("whdel-1", "t1", 1).unwrap());
    let (state, _) = store.intake_webhook(&record).unwrap();
    assert_eq!(state, "posting");
    store
        .record_webhook_filter_reason("whdel-1", "semantic filter: no")
        .unwrap();
    let listed = store.list_deliveries("t1", 10).unwrap();
    assert_eq!(listed[0].error.as_deref(), Some("semantic filter: no"));
}

#[test]
fn schedule_store_open_quarantines_corrupt_db_and_recreates_clean_store() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(SCHEDULED_TASKS_DB_FILE);
    let (wal, shm) = (
        sqlite_sidecar_path(&db, "-wal"),
        sqlite_sidecar_path(&db, "-shm"),
    );
    std::fs::write(&wal, b"orphan").unwrap();
    std::fs::create_dir(&shm).unwrap();
    assert!(ScheduleStore::open(dir.path()).is_err() && !db.exists());
    std::fs::remove_dir(&shm).unwrap();
    drop(ScheduleStore::open(dir.path()).unwrap());
    assert!(db.is_file() && std::fs::read(&wal).unwrap_or_default() != b"orphan");
    let corrupt = b"corrupt scheduled-tasks sqlite header";
    std::fs::write(&db, corrupt).unwrap();
    std::fs::write(&wal, b"stale wal").unwrap();
    let mut store = ScheduleStore::open(dir.path()).unwrap();
    assert!(std::fs::read_dir(dir.path()).unwrap().any(|entry| {
        let f = entry.unwrap();
        let name = f.file_name();
        name.to_string_lossy().contains(".corrupt-") && std::fs::read(f.path()).unwrap() == corrupt
    }));
    assert_ne!(std::fs::read(wal).unwrap_or_default(), b"stale wal");
    let task = sample_due_task("recovered", 1000);
    store.insert_task(&task).unwrap();
    assert!(store.get_task("recovered").unwrap().is_some());
}

#[test]
fn resilience_columns_migrate_on_older_db_and_reject_overrun_policy_on_webhooks() {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut store = ScheduleStore::open(dir.path()).unwrap();
        store
            .insert_task(&sample_due_task("periodic", 1000))
            .unwrap();
        let mut wh = sample_due_task("hook", 1000);
        wh.schedule = StoredSchedule::Webhook {
            signature: None,
            max_delivery_age_minutes: None,
            dedupe: None,
            filters: None,
            allow_checks_without_pull_request: None,
            capture_mode: None,
        };
        store.insert_task(&wh).unwrap();
    }
    {
        let conn = Connection::open(dir.path().join(SCHEDULED_TASKS_DB_FILE)).unwrap();
        for col in [
            "consecutive_failures",
            "auto_disabled_at_ms",
            "last_failure_notice_at_ms",
            "overrun_policy",
            "coalesced_pending_at_ms",
            "skipped_overrun_count",
            "last_overrun_skip_json",
        ] {
            conn.execute_batch(&format!("ALTER TABLE scheduled_tasks DROP COLUMN {col};"))
                .unwrap();
        }
    }
    let mut store = ScheduleStore::open(dir.path()).unwrap();
    let state = store.resilience_state("periodic").unwrap().unwrap();
    assert_eq!(state.consecutive_failures, 0);
    assert_eq!(
        state.overrun_policy,
        super::super::OverrunPolicy::SkipNextRun
    );
    assert!(matches!(
        store.set_overrun_policy("hook", super::super::OverrunPolicy::CoalesceOne, 2000),
        Err(ScheduleError::InvalidRequest(_))
    ));
}
