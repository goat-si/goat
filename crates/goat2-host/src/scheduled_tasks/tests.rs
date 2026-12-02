use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use chrono::{FixedOffset, TimeZone, Utc};
use goat2_contracts::{ModelSelection, ProviderInstanceId, RuntimeMode};

use super::time::{compute_next_fixed_time_in_tz, compute_next_run_ms, format_rfc3339_ms};
use super::{
    CreateTaskRequest, LastRunRecord, LastRunStatus, MAX_RECENT_RUNS, NewWebhookDelivery,
    ScheduleClock, ScheduleError, ScheduleStore, ScheduledTaskService, StoredNotificationPolicy,
    StoredSchedule, StoredWebhookFilter, StoredWebhookFilterOp, StoredWebhookSignature,
    UpdateTaskRequest, WEBHOOK_URL_UNAVAILABLE_REASON, parse_time_of_day,
};

fn fixed_clock(initial_ms: i64) -> (Arc<AtomicI64>, ScheduleClock) {
    let now = Arc::new(AtomicI64::new(initial_ms));
    let cloned = Arc::clone(&now);
    let clock: ScheduleClock = Arc::new(move || cloned.load(Ordering::SeqCst));
    (now, clock)
}

fn base_interval_request(project_id: &str, title: &str) -> CreateTaskRequest {
    CreateTaskRequest {
        project_id: project_id.to_owned(),
        title: title.to_owned(),
        prompt: "Check deployment health".to_owned(),
        enabled: true,
        bound_thread_id: None,
        fresh_session: false,
        schedule: StoredSchedule::Interval { every_ms: 60_000 },
        notification_policy: StoredNotificationPolicy::AllRuns,
        webhook_secret: None,
        webhook_signature_secret_ref: None,
        creator_model_selection: None,
        creator_runtime_mode: None,
        creator_cwd: None,
    }
}

#[test]
fn parse_time_of_day_validates_strict_hh_mm() {
    assert_eq!(parse_time_of_day("00:00"), Ok((0, 0)));
    assert_eq!(parse_time_of_day("09:30"), Ok((9, 30)));
    assert_eq!(parse_time_of_day("23:59"), Ok((23, 59)));

    for bad in [
        "24:00", "12:60", "9:00", "09:5", "abc", "-1:00", "09:00:00", "",
    ] {
        assert!(
            parse_time_of_day(bad).is_err(),
            "expected '{bad}' to be rejected"
        );
    }
}

#[test]
fn interval_and_webhook_next_run_computation() {
    let now = 1_796_153_400_000_i64; // 2026-12-01T19:30:00.000Z
    assert_eq!(format_rfc3339_ms(now), "2026-12-01T19:30:00.000Z");

    assert_eq!(
        compute_next_run_ms(&StoredSchedule::Interval { every_ms: 30_000 }, now),
        Some(now + 30_000)
    );
    assert_eq!(
        compute_next_run_ms(&StoredSchedule::Interval { every_ms: 0 }, now),
        None
    );
    assert_eq!(
        compute_next_run_ms(
            &StoredSchedule::Webhook {
                signature: None,
                max_delivery_age_minutes: None,
                dedupe: None,
                filters: None,
                allow_checks_without_pull_request: None,
            },
            now
        ),
        None
    );
}

#[test]
fn fixed_time_same_day_before_after_and_weekday_rollover() {
    // 2026-12-01 is a Tuesday (weekday = 2, where Sunday = 0).
    let tuesday_0830_utc = Utc
        .with_ymd_and_hms(2026, 12, 1, 8, 30, 0)
        .unwrap()
        .timestamp_millis();

    // Before target time (09:00) on same day -> fires today at 09:00 UTC.
    let same_day = compute_next_fixed_time_in_tz(&Utc, 9, 0, None, tuesday_0830_utc).unwrap();
    assert_eq!(format_rfc3339_ms(same_day), "2026-12-01T09:00:00.000Z");

    // Exactly at target time (08:30) -> must be strictly after now_ms, so next day (Wednesday).
    let exact_time = compute_next_fixed_time_in_tz(&Utc, 8, 30, None, tuesday_0830_utc).unwrap();
    assert_eq!(format_rfc3339_ms(exact_time), "2026-12-02T08:30:00.000Z");

    // Past target time (07:00) -> rolls over to next day (Wednesday 07:00 UTC).
    let next_day = compute_next_fixed_time_in_tz(&Utc, 7, 0, None, tuesday_0830_utc).unwrap();
    assert_eq!(format_rfc3339_ms(next_day), "2026-12-02T07:00:00.000Z");

    // Weekday filter: Monday (1) and Friday (5). On Tuesday -> rolls forward to Friday 2026-12-04.
    let next_friday =
        compute_next_fixed_time_in_tz(&Utc, 9, 0, Some(&[1, 5]), tuesday_0830_utc).unwrap();
    assert_eq!(format_rfc3339_ms(next_friday), "2026-12-04T09:00:00.000Z");

    // On Friday 2026-12-04 at 10:00 UTC with weekdays [1, 5] at 09:00 -> rolls to Monday 2026-12-07.
    let friday_1000_utc = Utc
        .with_ymd_and_hms(2026, 12, 4, 10, 0, 0)
        .unwrap()
        .timestamp_millis();
    let next_monday =
        compute_next_fixed_time_in_tz(&Utc, 9, 0, Some(&[1, 5]), friday_1000_utc).unwrap();
    assert_eq!(format_rfc3339_ms(next_monday), "2026-12-07T09:00:00.000Z");

    // Fixed timezone offset (+09:00): 2026-12-01T08:30Z is 17:30+09:00.
    // Target 18:00+09:00 is 09:00Z on the same day.
    let kst = FixedOffset::east_opt(9 * 3600).unwrap();
    let same_day_kst = compute_next_fixed_time_in_tz(&kst, 18, 0, None, tuesday_0830_utc).unwrap();
    assert_eq!(format_rfc3339_ms(same_day_kst), "2026-12-01T09:00:00.000Z");

    // Public compute_next_run_ms uses chrono::Local and returns a future timestamp.
    let local_next = compute_next_run_ms(
        &StoredSchedule::FixedTime {
            time_of_day: "12:00".to_owned(),
            weekdays: None,
        },
        tuesday_0830_utc,
    )
    .unwrap();
    assert!(local_next > tuesday_0830_utc);
}

#[test]
fn sqlite_persistence_survives_drop_and_reopen_without_leaking_secret() {
    let dir = tempfile::tempdir().unwrap();
    let base_now = 1_796_153_400_000_i64;
    let (_, clock) = fixed_clock(base_now);

    let (interval_id, webhook_id, orig_token) = {
        let svc = ScheduledTaskService::open(dir.path(), Some(clock.clone())).unwrap();

        let mut req1 = base_interval_request("proj_a", "Nightly checks");
        req1.creator_model_selection = Some(ModelSelection {
            instance_id: ProviderInstanceId::new("codex"),
            model: "gpt-6-astra".to_owned(),
            options: None,
        });
        req1.creator_runtime_mode = Some(RuntimeMode::AutoAcceptEdits);
        req1.creator_cwd = Some("/workspace/proj-a".to_owned());
        let view1 = svc.create_task(req1).unwrap();

        // Check GOAT 1 TaskView JSON shape for non-webhook task.
        let json1 = serde_json::to_value(&view1).unwrap();
        assert_eq!(json1["routineMode"], serde_json::Value::Null);
        assert_eq!(json1["scheduledTaskId"], view1.scheduled_task_id);
        assert_eq!(json1["nextRunAt"], "2026-12-01T19:31:00.000Z");
        assert_eq!(json1["lastRunStatus"], "never");
        assert_eq!(json1["webhookUrl"], serde_json::Value::Null);
        assert_eq!(
            json1["webhookUrlUnavailableReason"],
            serde_json::Value::Null
        );
        assert_eq!(json1["webhookSignature"], serde_json::Value::Null);
        assert_eq!(json1["webhookSignatureSecretRef"], serde_json::Value::Null);

        let raw_secret = "whsec_super_secret_do_not_persist_in_json";
        let req2 = CreateTaskRequest {
            project_id: "proj_a".to_owned(),
            title: "GitHub PR hook".to_owned(),
            prompt: "Review PR payload".to_owned(),
            enabled: true,
            bound_thread_id: None,
            fresh_session: false,
            schedule: StoredSchedule::Webhook {
                signature: Some(StoredWebhookSignature {
                    header: "x-hub-signature-256".to_owned(),
                    prefix: Some("sha256=".to_owned()),
                    encoding: Some("hex".to_owned()),
                    required: Some(true),
                    secret_set: false,
                    secret_ref: None,
                }),
                max_delivery_age_minutes: Some(15),
                dedupe: None,
                filters: Some(vec![StoredWebhookFilter {
                    path: "action".to_owned(),
                    op: StoredWebhookFilterOp::Equals,
                    value: Some(serde_json::json!("opened")),
                }]),
                allow_checks_without_pull_request: Some(false),
            },
            notification_policy: StoredNotificationPolicy::FailedRunsOnly,
            webhook_secret: Some(raw_secret.to_owned()),
            webhook_signature_secret_ref: Some("secret_ref_gh".to_owned()),
            creator_model_selection: None,
            creator_runtime_mode: None,
            creator_cwd: None,
        };
        let view2 = svc.create_task(req2).unwrap();
        let json2 = serde_json::to_value(&view2).unwrap();
        assert_eq!(json2["routineMode"], serde_json::Value::Null);
        assert_eq!(json2["nextRunAt"], serde_json::Value::Null);
        assert_eq!(json2["webhookUrl"], serde_json::Value::Null);
        assert_eq!(
            json2["webhookUrlUnavailableReason"],
            WEBHOOK_URL_UNAVAILABLE_REASON
        );
        assert_eq!(json2["webhookSignature"], "set");
        assert_eq!(json2["schedule"]["signature"]["secretSet"], true);
        assert_eq!(json2["webhookSignatureSecretRef"], "secret_ref_gh");

        // Raw secret must never appear in serialized TaskView JSON.
        let view2_str = serde_json::to_string(&view2).unwrap();
        assert!(!view2_str.contains(raw_secret));

        let rec2 = svc.get_task(&view2.scheduled_task_id).unwrap().unwrap();
        assert!(rec2.webhook_secret_digest.is_some());
        assert_ne!(rec2.webhook_secret_digest.as_deref(), Some(raw_secret));
        let token = rec2.webhook_token.clone().expect("webhook token minted");
        (view1.scheduled_task_id, view2.scheduled_task_id, token)
    };

    // Reopen from disk and confirm everything persisted intact.
    let reopened = ScheduledTaskService::open(dir.path(), Some(clock)).unwrap();
    let rec1 = reopened.get_task(&interval_id).unwrap().unwrap();
    assert_eq!(rec1.title, "Nightly checks");
    assert_eq!(rec1.next_run_at_ms, Some(base_now + 60_000));
    assert_eq!(rec1.creator_cwd.as_deref(), Some("/workspace/proj-a"));
    assert_eq!(
        rec1.creator_runtime_mode,
        Some(RuntimeMode::AutoAcceptEdits)
    );
    assert_eq!(
        rec1.creator_model_selection
            .as_ref()
            .map(|m| m.model.as_str()),
        Some("gpt-6-astra")
    );

    let rec2 = reopened.get_task(&webhook_id).unwrap().unwrap();
    assert_eq!(rec2.webhook_token.as_deref(), Some(orig_token.as_str()));
    assert_eq!(
        rec2.webhook_signature_secret_ref.as_deref(),
        Some("secret_ref_gh")
    );
    assert!(rec2.webhook_secret_digest.is_some());
}

#[test]
fn create_list_update_pause_resume_unbind_filters_token_rotation_and_delete() {
    let base_now = 1_796_153_400_000_i64;
    let (clock_now, clock) = fixed_clock(base_now);
    let svc = ScheduledTaskService::in_memory(Some(clock)).unwrap();

    // Create tasks in two projects.
    let mut req_a = base_interval_request("proj_a", "Task A");
    req_a.bound_thread_id = Some("thr_bound_1".to_owned());
    req_a.notification_policy = StoredNotificationPolicy::ImportantUpdates;
    let task_a = svc.create_task(req_a).unwrap();

    let req_b = base_interval_request("proj_b", "Task B");
    let task_b = svc.create_task(req_b).unwrap();

    // List filtered by project.
    assert_eq!(svc.list_tasks(None).unwrap().len(), 2);
    let list_a = svc.list_tasks(Some("proj_a")).unwrap();
    assert_eq!(list_a.len(), 1);
    assert_eq!(list_a[0].scheduled_task_id, task_a.scheduled_task_id);

    // Cross-project update/delete refused.
    let err = svc
        .update_task(UpdateTaskRequest {
            id: task_a.scheduled_task_id.clone(),
            caller_project_id: Some("proj_b".to_owned()),
            title: Some("Hijack".to_owned()),
            ..Default::default()
        })
        .unwrap_err();
    assert!(matches!(err, ScheduleError::PermissionDenied(_)));

    // Pause clears nextRunAt.
    let paused = svc
        .update_task(UpdateTaskRequest {
            id: task_a.scheduled_task_id.clone(),
            caller_project_id: Some("proj_a".to_owned()),
            enabled: Some(false),
            ..Default::default()
        })
        .unwrap();
    assert!(!paused.enabled);
    assert_eq!(paused.next_run_at, None);
    assert_eq!(paused.title, "Task A"); // omitted field preserved

    // Advance clock and resume -> recomputes nextRunAt from new clock time.
    clock_now.store(base_now + 120_000, Ordering::SeqCst);
    let resumed = svc
        .update_task(UpdateTaskRequest {
            id: task_a.scheduled_task_id.clone(),
            caller_project_id: Some("proj_a".to_owned()),
            enabled: Some(true),
            ..Default::default()
        })
        .unwrap();
    assert!(resumed.enabled);
    assert_eq!(
        resumed.next_run_at.as_deref(),
        Some(format_rfc3339_ms(base_now + 180_000).as_str())
    );

    // Unbinding an important_updates task without changing notification_policy is refused.
    let unbind_err = svc
        .update_task(UpdateTaskRequest {
            id: task_a.scheduled_task_id.clone(),
            caller_project_id: Some("proj_a".to_owned()),
            bound_thread_id: Some(None),
            ..Default::default()
        })
        .unwrap_err();
    assert!(matches!(unbind_err, ScheduleError::InvalidRequest(_)));

    // Unbinding succeeds when notification_policy is changed to all_runs or failed_runs_only.
    let unbound = svc
        .update_task(UpdateTaskRequest {
            id: task_a.scheduled_task_id.clone(),
            caller_project_id: Some("proj_a".to_owned()),
            bound_thread_id: Some(None),
            notification_policy: Some(StoredNotificationPolicy::AllRuns),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(unbound.bound_thread_id, None);
    assert_eq!(
        unbound.notification_policy,
        StoredNotificationPolicy::AllRuns
    );

    // Switch task_a to webhook with filters, preserve filters on metadata update, clear filters,
    // then switch away & back to verify token rotation.
    let filter = StoredWebhookFilter {
        path: "action".to_owned(),
        op: StoredWebhookFilterOp::Equals,
        value: Some(serde_json::json!("opened")),
    };
    let as_webhook = svc
        .update_task(UpdateTaskRequest {
            id: task_a.scheduled_task_id.clone(),
            caller_project_id: Some("proj_a".to_owned()),
            schedule: Some(StoredSchedule::Webhook {
                signature: None,
                max_delivery_age_minutes: Some(10),
                dedupe: None,
                filters: Some(vec![filter.clone()]),
                allow_checks_without_pull_request: None,
            }),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(as_webhook.next_run_at, None);
    let token_1 = svc
        .get_task(&task_a.scheduled_task_id)
        .unwrap()
        .unwrap()
        .webhook_token
        .expect("token 1");

    // Metadata-only update preserves webhook filters and token.
    let preserved = svc
        .update_task(UpdateTaskRequest {
            id: task_a.scheduled_task_id.clone(),
            caller_project_id: Some("proj_a".to_owned()),
            title: Some("Task A Webhook".to_owned()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(preserved.title, "Task A Webhook");
    match &preserved.schedule {
        StoredSchedule::Webhook { filters, .. } => {
            assert_eq!(filters.as_deref(), Some(&[filter][..]))
        }
        other => panic!("expected webhook schedule, got {other:?}"),
    }
    assert_eq!(
        svc.get_task(&task_a.scheduled_task_id)
            .unwrap()
            .unwrap()
            .webhook_token
            .as_deref(),
        Some(token_1.as_str())
    );

    // Explicitly clearing webhook filters removes them while keeping webhook schedule & token.
    let cleared = svc
        .update_task(UpdateTaskRequest {
            id: task_a.scheduled_task_id.clone(),
            caller_project_id: Some("proj_a".to_owned()),
            webhook_filters: Some(None),
            ..Default::default()
        })
        .unwrap();
    match &cleared.schedule {
        StoredSchedule::Webhook { filters, .. } => assert_eq!(*filters, None),
        other => panic!("expected webhook schedule, got {other:?}"),
    }

    // Move away from webhook -> clears token.
    svc.update_task(UpdateTaskRequest {
        id: task_a.scheduled_task_id.clone(),
        caller_project_id: Some("proj_a".to_owned()),
        schedule: Some(StoredSchedule::Interval { every_ms: 30_000 }),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        svc.get_task(&task_a.scheduled_task_id)
            .unwrap()
            .unwrap()
            .webhook_token,
        None
    );

    // Move back to webhook -> rotates to a brand-new token.
    svc.update_task(UpdateTaskRequest {
        id: task_a.scheduled_task_id.clone(),
        caller_project_id: Some("proj_a".to_owned()),
        schedule: Some(StoredSchedule::Webhook {
            signature: None,
            max_delivery_age_minutes: None,
            dedupe: None,
            filters: None,
            allow_checks_without_pull_request: None,
        }),
        ..Default::default()
    })
    .unwrap();
    let token_2 = svc
        .get_task(&task_a.scheduled_task_id)
        .unwrap()
        .unwrap()
        .webhook_token
        .expect("token 2");
    assert_ne!(token_1, token_2);

    // Delete task_b: refused for wrong project, succeeds for owner project, false on repeat.
    assert!(matches!(
        svc.delete_task(&task_b.scheduled_task_id, Some("proj_a")),
        Err(ScheduleError::PermissionDenied(_))
    ));
    assert!(
        svc.delete_task(&task_b.scheduled_task_id, Some("proj_b"))
            .unwrap()
    );
    assert!(
        !svc.delete_task(&task_b.scheduled_task_id, Some("proj_b"))
            .unwrap()
    );
}

#[test]
fn webhook_deliveries_ordered_newest_first_and_cascade_deleted() {
    let base_now = 1_796_153_400_000_i64;
    let (_, clock) = fixed_clock(base_now);
    let svc = ScheduledTaskService::in_memory(Some(clock)).unwrap();

    let task = svc
        .create_task(CreateTaskRequest {
            project_id: "proj_wh".to_owned(),
            title: "Webhook Listener".to_owned(),
            prompt: "Handle event".to_owned(),
            enabled: true,
            bound_thread_id: None,
            fresh_session: false,
            schedule: StoredSchedule::Webhook {
                signature: None,
                max_delivery_age_minutes: None,
                dedupe: None,
                filters: None,
                allow_checks_without_pull_request: None,
            },
            notification_policy: StoredNotificationPolicy::AllRuns,
            webhook_secret: None,
            webhook_signature_secret_ref: None,
            creator_model_selection: None,
            creator_runtime_mode: None,
            creator_cwd: None,
        })
        .unwrap();

    let d1 = svc
        .record_delivery(NewWebhookDelivery {
            id: Some("whdel_1".to_owned()),
            task_id: task.scheduled_task_id.clone(),
            received_at_ms: Some(base_now + 1_000),
            method: "POST".to_owned(),
            content_type: Some("application/json".to_owned()),
            body_bytes: 128,
            outcome: "accepted".to_owned(),
            signature_verified: true,
            pending_window: Some(false),
            firing_accepted: Some(true),
            missing_fields: vec![],
            error: None,
        })
        .unwrap();
    let d3 = svc
        .record_delivery(NewWebhookDelivery {
            id: Some("whdel_3".to_owned()),
            task_id: task.scheduled_task_id.clone(),
            received_at_ms: Some(base_now + 3_000),
            method: "POST".to_owned(),
            content_type: Some("application/json".to_owned()),
            body_bytes: 64,
            outcome: "rejected_missing_fields".to_owned(),
            signature_verified: false,
            pending_window: None,
            firing_accepted: Some(false),
            missing_fields: vec!["pull_request.number".to_owned()],
            error: Some("missing required fields".to_owned()),
        })
        .unwrap();
    let d2 = svc
        .record_delivery(NewWebhookDelivery {
            id: Some("whdel_2".to_owned()),
            task_id: task.scheduled_task_id.clone(),
            received_at_ms: Some(base_now + 2_000),
            method: "POST".to_owned(),
            content_type: Some("application/json".to_owned()),
            body_bytes: 256,
            outcome: "deduped".to_owned(),
            signature_verified: true,
            pending_window: Some(true),
            firing_accepted: Some(false),
            missing_fields: vec![],
            error: None,
        })
        .unwrap();

    let listed = svc
        .list_deliveries(&task.scheduled_task_id, Some("proj_wh"))
        .unwrap();
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[0].id, d3.id);
    assert_eq!(listed[1].id, d2.id);
    assert_eq!(listed[2].id, d1.id);
    assert_eq!(listed[0].missing_fields, vec!["pull_request.number"]);
    assert_eq!(listed[0].error.as_deref(), Some("missing required fields"));

    // Wrong project is rejected.
    assert!(matches!(
        svc.list_deliveries(&task.scheduled_task_id, Some("other")),
        Err(ScheduleError::PermissionDenied(_))
    ));

    // Deleting the task removes deliveries cleanly and subsequent list returns NotFound.
    assert!(
        svc.delete_task(&task.scheduled_task_id, Some("proj_wh"))
            .unwrap()
    );
    assert!(matches!(
        svc.list_deliveries(&task.scheduled_task_id, Some("proj_wh")),
        Err(ScheduleError::NotFound(_))
    ));
}

#[test]
fn store_claim_due_tasks_advances_next_run_atomically_and_caps_recent_runs() {
    let mut store = ScheduleStore::open_in_memory().unwrap();
    let t0 = 1_796_153_400_000_i64;
    let task = super::TaskRecord {
        id: "sched_due_1".to_owned(),
        project_id: "proj_1".to_owned(),
        title: "Heartbeat".to_owned(),
        prompt: "Ping".to_owned(),
        enabled: true,
        bound_thread_id: None,
        fresh_session: false,
        schedule: StoredSchedule::Interval { every_ms: 10_000 },
        notification_policy: StoredNotificationPolicy::AllRuns,
        next_run_at_ms: Some(t0 + 10_000),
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
        created_at_ms: t0,
        updated_at_ms: t0,
    };
    store.insert_task(&task).unwrap();

    // Not due yet at t0 + 9_999.
    assert!(store.claim_due_tasks(t0 + 9_999).unwrap().is_empty());

    // Due at t0 + 10_000 -> claimed once and next_run_at_ms immediately advances to t0 + 20_000.
    let claimed = store.claim_due_tasks(t0 + 10_000).unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].next_run_at_ms, Some(t0 + 20_000));

    // Claiming again at the same timestamp returns nothing (no double fire).
    assert!(store.claim_due_tasks(t0 + 10_000).unwrap().is_empty());

    // Record MAX_RECENT_RUNS + 2 dispatches and confirm recent_runs caps at MAX_RECENT_RUNS
    // and recent_runs_incomplete flips to true.
    for i in 0..(MAX_RECENT_RUNS + 2) {
        let ts = t0 + ((i as i64) + 1) * 1_000;
        let firing_id = format!("fire_{i}");
        let rec = LastRunRecord {
            firing_id: firing_id.clone(),
            run_id: Some(format!("run_{i}")),
            thread_id: Some("thr_1".to_owned()),
            status: "running".to_owned(),
            dispatch_status: "accepted".to_owned(),
            started_at: format_rfc3339_ms(ts),
            finished_at: None,
            error: None,
        };
        store
            .record_dispatch_started("sched_due_1", ts, None, rec)
            .unwrap();
        store
            .record_run_finished(
                "sched_due_1",
                &firing_id,
                Some(&format!("run_{i}")),
                true,
                ts + 500,
                None,
            )
            .unwrap();
    }

    let final_rec = store.get_task("sched_due_1").unwrap().unwrap();
    let view = final_rec.to_view();
    assert_eq!(view.run_count, (MAX_RECENT_RUNS + 2) as u64);
    assert_eq!(view.recent_runs.len(), MAX_RECENT_RUNS);
    assert!(view.recent_runs_incomplete);
    assert_eq!(view.last_run_status, LastRunStatus::Succeeded);
    assert_eq!(
        view.last_run.as_ref().map(|r| r.status.as_str()),
        Some("completed")
    );
}

#[test]
fn dst_fallback_ambiguous_hour_fires_once_per_day() {
    use chrono::{FixedOffset, LocalResult, NaiveDate, NaiveDateTime, TimeZone};

    /// Test timezone simulating a fall-back DST transition on 2026-11-01 where 01:00..02:00
    /// repeats (UTC-4 before fall-back, UTC-5 after).
    #[derive(Clone, Copy)]
    struct FallbackTz;

    impl TimeZone for FallbackTz {
        type Offset = FixedOffset;

        fn from_offset(_offset: &Self::Offset) -> Self {
            Self
        }

        fn offset_from_local_date(&self, local: &NaiveDate) -> LocalResult<Self::Offset> {
            let cut = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
            if *local < cut {
                LocalResult::Single(FixedOffset::west_opt(4 * 3600).unwrap())
            } else {
                LocalResult::Single(FixedOffset::west_opt(5 * 3600).unwrap())
            }
        }

        fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<Self::Offset> {
            let dst_start = NaiveDate::from_ymd_opt(2026, 11, 1)
                .unwrap()
                .and_hms_opt(1, 0, 0)
                .unwrap();
            let dst_end = NaiveDate::from_ymd_opt(2026, 11, 1)
                .unwrap()
                .and_hms_opt(2, 0, 0)
                .unwrap();
            if *local >= dst_start && *local < dst_end {
                LocalResult::Ambiguous(
                    FixedOffset::west_opt(4 * 3600).unwrap(),
                    FixedOffset::west_opt(5 * 3600).unwrap(),
                )
            } else if *local < dst_start {
                LocalResult::Single(FixedOffset::west_opt(4 * 3600).unwrap())
            } else {
                LocalResult::Single(FixedOffset::west_opt(5 * 3600).unwrap())
            }
        }

        fn offset_from_utc_date(&self, utc: &NaiveDate) -> Self::Offset {
            let cut = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
            if *utc < cut {
                FixedOffset::west_opt(4 * 3600).unwrap()
            } else {
                FixedOffset::west_opt(5 * 3600).unwrap()
            }
        }

        fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> Self::Offset {
            // Fall-back happens at 06:00:00Z (02:00 EDT -> 01:00 EST).
            let cut = NaiveDate::from_ymd_opt(2026, 11, 1)
                .unwrap()
                .and_hms_opt(6, 0, 0)
                .unwrap();
            if *utc < cut {
                FixedOffset::west_opt(4 * 3600).unwrap()
            } else {
                FixedOffset::west_opt(5 * 3600).unwrap()
            }
        }
    }

    // 2026-11-01 01:30 EDT == 2026-11-01 05:30:00Z (earliest occurrence)
    // 2026-11-01 01:30 EST == 2026-11-01 06:30:00Z (repeated occurrence — must NOT fire again!)
    let earliest_ms = Utc
        .with_ymd_and_hms(2026, 11, 1, 5, 30, 0)
        .unwrap()
        .timestamp_millis();
    let before_ms = earliest_ms - 60_000;
    let next_before = compute_next_fixed_time_in_tz(&FallbackTz, 1, 30, None, before_ms).unwrap();
    assert_eq!(next_before, earliest_ms);

    // Immediately after firing at `earliest_ms`, recomputing must advance to 2026-11-02 01:30 EST
    // (06:30:00Z on Nov 2), NOT 2026-11-01 01:30 EST (06:30:00Z on Nov 1)!
    let next_after = compute_next_fixed_time_in_tz(&FallbackTz, 1, 30, None, earliest_ms).unwrap();
    let expected_next_day = Utc
        .with_ymd_and_hms(2026, 11, 2, 6, 30, 0)
        .unwrap()
        .timestamp_millis();
    assert_eq!(next_after, expected_next_day);
}

#[test]
fn reopen_settles_stale_running_tasks_to_failed() {
    let dir = tempfile::tempdir().unwrap();
    let t0 = 1_764_616_800_000i64;
    let task_id = {
        let mut store = ScheduleStore::open(dir.path()).unwrap();
        let task = super::TaskRecord {
            id: "sched_stale_1".to_owned(),
            project_id: "proj_1".to_owned(),
            title: "Interrupted job".to_owned(),
            prompt: "Run job".to_owned(),
            enabled: true,
            bound_thread_id: None,
            fresh_session: false,
            schedule: StoredSchedule::Interval { every_ms: 60_000 },
            notification_policy: StoredNotificationPolicy::AllRuns,
            next_run_at_ms: Some(t0 + 60_000),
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
            created_at_ms: t0,
            updated_at_ms: t0,
        };
        store.insert_task(&task).unwrap();
        let rec = LastRunRecord {
            firing_id: "fire_stale".to_owned(),
            run_id: Some("run_stale".to_owned()),
            thread_id: Some("thr_stale".to_owned()),
            status: "running".to_owned(),
            dispatch_status: "accepted".to_owned(),
            started_at: format_rfc3339_ms(t0),
            finished_at: None,
            error: None,
        };
        store
            .record_dispatch_started(&task.id, t0, None, rec)
            .unwrap();
        task.id
    };

    // Reopen through ScheduledTaskService::open -> stale running row is settled to failed.
    let (_, clock) = fixed_clock(t0 + 10_000);
    let svc = ScheduledTaskService::open(dir.path(), Some(clock)).unwrap();
    let view = svc.get_task_view(&task_id).unwrap().unwrap();
    assert_eq!(view.last_run_status, LastRunStatus::Failed);
    assert_eq!(
        view.last_run_error.as_deref(),
        Some("interrupted by host restart")
    );
    assert_eq!(
        view.last_run.as_ref().map(|r| r.status.as_str()),
        Some("failed")
    );
    assert!(
        view.last_run
            .as_ref()
            .and_then(|r| r.finished_at.as_ref())
            .is_some()
    );
}

#[test]
fn scheduled_tasks_store_enables_incremental_auto_vacuum_and_checkpoints_wal() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = ScheduleStore::open(dir.path()).unwrap();
    let db_path = dir.path().join(super::SCHEDULED_TASKS_DB_FILE);

    {
        let raw = rusqlite::Connection::open(&db_path).unwrap();
        let auto_vacuum: i64 = raw
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(
            auto_vacuum, 2,
            "expected scheduled-tasks.sqlite auto_vacuum = INCREMENTAL (2)"
        );
    }

    let t0 = 1_770_000_000_000i64;
    let payload = "p".repeat(8192);
    for i in 0..32 {
        let task = super::TaskRecord {
            id: format!("task_hygiene_{i}"),
            project_id: "proj_1".to_owned(),
            title: format!("Hygiene task {i}"),
            prompt: payload.clone(),
            enabled: true,
            bound_thread_id: None,
            fresh_session: true,
            schedule: StoredSchedule::Interval { every_ms: 300_000 },
            notification_policy: StoredNotificationPolicy::AllRuns,
            next_run_at_ms: Some(t0 + 300_000),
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
            created_at_ms: t0,
            updated_at_ms: t0,
        };
        store.insert_task(&task).unwrap();
    }
    for i in 0..24 {
        assert!(store.delete_task(&format!("task_hygiene_{i}")).unwrap());
    }

    let freelist_before: i64 = {
        let raw = rusqlite::Connection::open(&db_path).unwrap();
        raw.pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap()
    };
    assert!(
        freelist_before > 20,
        "expected > 20 freelist pages before vacuum, got {freelist_before}"
    );

    store.maintain(true);

    let freelist_after: i64 = {
        let raw = rusqlite::Connection::open(&db_path).unwrap();
        raw.pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap()
    };
    assert!(
        freelist_before - freelist_after >= 20,
        "expected incremental_vacuum to free >= 20 pages in one pass (before={freelist_before}, after={freelist_after})"
    );

    let mut wal_name = db_path.as_os_str().to_owned();
    wal_name.push("-wal");
    let wal_path = std::path::PathBuf::from(wal_name);
    if wal_path.exists() {
        assert_eq!(
            std::fs::metadata(&wal_path).unwrap().len(),
            0,
            "expected scheduled-tasks.sqlite-wal to be truncated to 0 bytes after maintenance"
        );
    }
    assert_eq!(store.list_tasks(None).unwrap().len(), 8);
}

#[test]
fn scheduled_tasks_store_migrates_legacy_auto_vacuum_none_to_incremental() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join(super::SCHEDULED_TASKS_DB_FILE);
    {
        let legacy = rusqlite::Connection::open(&db_path).unwrap();
        legacy.pragma_update(None, "journal_mode", "WAL").unwrap();
        legacy
            .execute_batch("CREATE TABLE legacy_marker (id INTEGER PRIMARY KEY);")
            .unwrap();
        let mode: i64 = legacy
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, 0);
    }

    let _store = ScheduleStore::open(dir.path()).unwrap();
    let raw = rusqlite::Connection::open(&db_path).unwrap();
    let mode: i64 = raw
        .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
        .unwrap();
    assert_eq!(
        mode, 2,
        "legacy scheduled-tasks.sqlite should migrate to INCREMENTAL (2)"
    );
}
