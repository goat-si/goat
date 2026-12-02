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
        compute_next_run_ms(&StoredSchedule::Interval { every_ms: 60_000 }, now),
        Some(now + 60_000)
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
        schedule: Some(StoredSchedule::Interval { every_ms: 120_000 }),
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

    // Not due yet at t0 + 59_999.
    assert!(store.claim_due_tasks(t0 + 59_999).unwrap().is_empty());

    // Due at t0 + 60_000 -> claimed once and next_run_at_ms immediately advances to t0 + 120_000.
    let claimed = store.claim_due_tasks(t0 + 60_000).unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].next_run_at_ms, Some(t0 + 120_000));

    // Claiming again at the same timestamp returns nothing (no double fire).
    assert!(store.claim_due_tasks(t0 + 60_000).unwrap().is_empty());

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
            requested_at: format_rfc3339_ms(ts),
            dispatched_at: Some(format_rfc3339_ms(ts + 10)),
            completed_at: None,
            error: None,
            notification_suppressed: None,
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
                Some(false),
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
            requested_at: format_rfc3339_ms(t0),
            dispatched_at: Some(format_rfc3339_ms(t0)),
            completed_at: None,
            error: None,
            notification_suppressed: None,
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
            .and_then(|r| r.completed_at.as_ref())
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

#[test]
fn interval_below_min_is_rejected_at_validation_create_and_update() {
    for bad in [0, 1, 1_000, 59_999] {
        let err = StoredSchedule::Interval { every_ms: bad }
            .validate_and_normalize()
            .unwrap_err();
        assert!(
            matches!(err, ScheduleError::InvalidRequest(_)),
            "expected InvalidRequest for every_ms={bad}, got {err:?}"
        );
    }
    assert!(
        StoredSchedule::Interval { every_ms: 60_000 }
            .validate_and_normalize()
            .is_ok()
    );

    let (_, clock) = fixed_clock(1_796_153_400_000);
    let svc = ScheduledTaskService::in_memory(Some(clock)).unwrap();

    let mut bad_create = base_interval_request("proj_a", "Sub-minute");
    bad_create.schedule = StoredSchedule::Interval { every_ms: 1 };
    assert!(matches!(
        svc.create_task(bad_create),
        Err(ScheduleError::InvalidRequest(_))
    ));

    let created = svc
        .create_task(base_interval_request("proj_a", "Valid minute"))
        .unwrap();
    let bad_update = svc.update_task(UpdateTaskRequest {
        id: created.scheduled_task_id,
        schedule: Some(StoredSchedule::Interval { every_ms: 59_999 }),
        ..Default::default()
    });
    assert!(matches!(bad_update, Err(ScheduleError::InvalidRequest(_))));
}

#[test]
fn claim_due_tasks_enforces_bounded_catch_up_grace_window() {
    use super::{MAX_CATCH_UP_GRACE_MS, MIN_CATCH_UP_GRACE_MS};

    assert_eq!(MIN_CATCH_UP_GRACE_MS, 120_000);
    assert_eq!(MAX_CATCH_UP_GRACE_MS, 7_200_000);

    let mut store = ScheduleStore::open_in_memory().unwrap();
    let t0 = 1_796_153_400_000_i64;
    let due_at = t0 + 60_000;

    let make_task = |id: &str, schedule: StoredSchedule, next_run_at_ms: i64| super::TaskRecord {
        id: id.to_owned(),
        project_id: "proj_1".to_owned(),
        title: id.to_owned(),
        prompt: "Ping".to_owned(),
        enabled: true,
        bound_thread_id: None,
        fresh_session: false,
        schedule,
        notification_policy: StoredNotificationPolicy::AllRuns,
        next_run_at_ms: Some(next_run_at_ms),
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

    // 1. Floor bound (2m): every_ms = 60_000 -> half = 30s, clamped UP to MIN_CATCH_UP_GRACE_MS (120_000 ms).
    store
        .insert_task(&make_task(
            "sched_floor_within",
            StoredSchedule::Interval { every_ms: 60_000 },
            due_at,
        ))
        .unwrap();
    store
        .insert_task(&make_task(
            "sched_floor_stale",
            StoredSchedule::Interval { every_ms: 60_000 },
            due_at - 1,
        ))
        .unwrap();

    let now_floor = due_at + MIN_CATCH_UP_GRACE_MS;
    let claimed = store.claim_due_tasks(now_floor).unwrap();
    let ids: Vec<&str> = claimed.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec!["sched_floor_within"]);

    let within = store.get_task("sched_floor_within").unwrap().unwrap();
    assert_eq!(within.next_run_at_ms, Some(now_floor + 60_000));
    let stale = store.get_task("sched_floor_stale").unwrap().unwrap();
    assert_eq!(stale.next_run_at_ms, Some(now_floor + 60_000));

    // 2. Interior (half-period): every_ms = 600_000 (10m) -> grace = 300_000 (5m).
    let mut store2 = ScheduleStore::open_in_memory().unwrap();
    store2
        .insert_task(&make_task(
            "sched_mid_within",
            StoredSchedule::Interval { every_ms: 600_000 },
            due_at,
        ))
        .unwrap();
    store2
        .insert_task(&make_task(
            "sched_mid_stale",
            StoredSchedule::Interval { every_ms: 600_000 },
            due_at - 1,
        ))
        .unwrap();
    let claimed_mid = store2.claim_due_tasks(due_at + 300_000).unwrap();
    assert_eq!(
        claimed_mid
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        vec!["sched_mid_within"]
    );

    // 3. Ceiling bound (2h): every_ms = 24h -> half = 12h, clamped DOWN to MAX_CATCH_UP_GRACE_MS (7_200_000 ms).
    let mut store3 = ScheduleStore::open_in_memory().unwrap();
    let day_ms = 24 * 60 * 60 * 1000;
    store3
        .insert_task(&make_task(
            "sched_ceil_within",
            StoredSchedule::Interval { every_ms: day_ms },
            due_at,
        ))
        .unwrap();
    store3
        .insert_task(&make_task(
            "sched_ceil_stale",
            StoredSchedule::Interval { every_ms: day_ms },
            due_at - 1,
        ))
        .unwrap();
    let claimed_ceil = store3
        .claim_due_tasks(due_at + MAX_CATCH_UP_GRACE_MS)
        .unwrap();
    assert_eq!(
        claimed_ceil
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        vec!["sched_ceil_within"]
    );

    // 4. FixedTime daily also clamps at MAX_CATCH_UP_GRACE_MS (2h).
    let fixed_grace = super::store::catch_up_grace_ms(
        &StoredSchedule::FixedTime {
            time_of_day: "09:00".to_owned(),
            weekdays: None,
        },
        due_at,
    )
    .unwrap();
    assert_eq!(fixed_grace, MAX_CATCH_UP_GRACE_MS);

    // 5. Startup load (`advance_expired_due_tasks`) advances expired overdue tasks while keeping
    //    tasks within `[2m, 2h]` catch-up grace ready to fire.
    let mut store4 = ScheduleStore::open_in_memory().unwrap();
    store4
        .insert_task(&make_task(
            "sched_load_within",
            StoredSchedule::Interval { every_ms: 60_000 },
            due_at,
        ))
        .unwrap();
    store4
        .insert_task(&make_task(
            "sched_load_expired",
            StoredSchedule::Interval { every_ms: 60_000 },
            due_at - 1,
        ))
        .unwrap();
    let advanced = store4
        .advance_expired_due_tasks(due_at + MIN_CATCH_UP_GRACE_MS)
        .unwrap();
    assert_eq!(advanced, 1);
    assert_eq!(
        store4
            .get_task("sched_load_within")
            .unwrap()
            .unwrap()
            .next_run_at_ms,
        Some(due_at)
    );
    assert_eq!(
        store4
            .get_task("sched_load_expired")
            .unwrap()
            .unwrap()
            .next_run_at_ms,
        Some(due_at + MIN_CATCH_UP_GRACE_MS + 60_000)
    );
}

#[test]
fn last_run_record_canonical_schema_and_legacy_deserialization() {
    let rec = LastRunRecord {
        firing_id: "fire_1".to_owned(),
        run_id: Some("run_1".to_owned()),
        thread_id: Some("thr_1".to_owned()),
        status: "completed".to_owned(),
        dispatch_status: "accepted".to_owned(),
        requested_at: "2026-12-01T10:00:00.000Z".to_owned(),
        dispatched_at: Some("2026-12-01T10:00:00.050Z".to_owned()),
        completed_at: Some("2026-12-01T10:00:05.000Z".to_owned()),
        error: None,
        notification_suppressed: Some(true),
    };
    let val = serde_json::to_value(&rec).unwrap();
    assert_eq!(val["requestedAt"], "2026-12-01T10:00:00.000Z");
    assert_eq!(val["dispatchedAt"], "2026-12-01T10:00:00.050Z");
    assert_eq!(val["completedAt"], "2026-12-01T10:00:05.000Z");
    assert_eq!(val["notificationSuppressed"], true);
    assert!(val.get("startedAt").is_none());
    assert!(val.get("finishedAt").is_none());

    // Pre-existing SQLite JSON with legacy `startedAt` / `finishedAt` still deserializes cleanly.
    let legacy: LastRunRecord = serde_json::from_value(serde_json::json!({
        "firingId": "fire_old",
        "runId": "run_old",
        "threadId": "thr_old",
        "status": "completed",
        "dispatchStatus": "accepted",
        "startedAt": "2026-12-01T09:00:00.000Z",
        "finishedAt": "2026-12-01T09:00:02.000Z",
        "error": null
    }))
    .unwrap();
    assert_eq!(legacy.requested_at, "2026-12-01T09:00:00.000Z");
    assert_eq!(legacy.dispatched_at, None);
    assert_eq!(
        legacy.completed_at.as_deref(),
        Some("2026-12-01T09:00:02.000Z")
    );
}

#[test]
fn notification_policy_and_silent_sentinel_matrix() {
    use super::runner::{is_silent_reply, should_notify_for_run};

    assert!(is_silent_reply("[SILENT]"));
    assert!(is_silent_reply("  [SILENT]\n"));
    assert!(is_silent_reply("[SILENT] nothing changed"));
    assert!(!is_silent_reply("[SILENTLY] changed"));
    assert!(!is_silent_reply("All systems nominal"));

    // AllRuns: notifies on every run (including [SILENT] successes).
    assert!(should_notify_for_run(
        StoredNotificationPolicy::AllRuns,
        true,
        Some("Build green")
    ));
    assert!(should_notify_for_run(
        StoredNotificationPolicy::AllRuns,
        true,
        Some("[SILENT]")
    ));
    assert!(should_notify_for_run(
        StoredNotificationPolicy::AllRuns,
        false,
        Some("[SILENT]")
    ));

    // FailedRunsOnly: suppresses all successes, notifies on failure.
    assert!(!should_notify_for_run(
        StoredNotificationPolicy::FailedRunsOnly,
        true,
        Some("Build green")
    ));
    assert!(!should_notify_for_run(
        StoredNotificationPolicy::FailedRunsOnly,
        true,
        Some("[SILENT]")
    ));
    assert!(should_notify_for_run(
        StoredNotificationPolicy::FailedRunsOnly,
        false,
        None
    ));

    // ImportantUpdates: suppresses succeeded + [SILENT], notifies on non-silent success or failure.
    assert!(should_notify_for_run(
        StoredNotificationPolicy::ImportantUpdates,
        true,
        Some("Alert: latency spiked")
    ));
    assert!(!should_notify_for_run(
        StoredNotificationPolicy::ImportantUpdates,
        true,
        Some("[SILENT]")
    ));
    assert!(should_notify_for_run(
        StoredNotificationPolicy::ImportantUpdates,
        false,
        Some("[SILENT]")
    ));
}

#[tokio::test]
async fn notification_policy_emits_or_suppresses_user_notified_end_to_end() {
    use std::time::{Duration, Instant};

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use goat2_contracts::{ClientFrame, LogEvent, ThreadKind};

    let run_case = |policy: StoredNotificationPolicy, reply: &'static str, fail: bool| async move {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let fake = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        let host = Host::open(
            HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "tok".into(),
                dir.path().display().to_string(),
            ),
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();

        let bound_tid = host
            .command(ClientFrame::StartThread {
                attachments: None,
                machine: None,
                req_id: "start-np".into(),
                client_request_id: "start-np".into(),
                kind: ThreadKind::User,
                title: Some("Notify target".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6-astra".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();

        let mut req = base_interval_request("default", "Policy check");
        req.bound_thread_id = Some(bound_tid.as_str().to_owned());
        req.notification_policy = policy;
        let created = host.scheduled_tasks().create_task(req).unwrap();
        let outcome = host
            .scheduled_tasks()
            .run_now(&host, &created.scheduled_task_id, None)
            .await
            .unwrap();
        assert_eq!(outcome.dispatch_status, "accepted");

        // Wait for the scheduled turn to become active in FakeEngine, then finish or fail it.
        let active_deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if fake.active_turn(&bound_tid).is_some() {
                break;
            }
            assert!(Instant::now() < active_deadline, "turn did not start");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        if fail {
            assert!(fake.crash(&bound_tid, "simulated failure"));
        } else {
            assert!(fake.finish_turn(&bound_tid, reply));
        }

        let deadline = Instant::now() + Duration::from_secs(10);
        let settled = loop {
            let view = host
                .scheduled_tasks()
                .get_task_view(&created.scheduled_task_id)
                .unwrap()
                .unwrap();
            if view.last_run_status != LastRunStatus::Running
                && view.last_run_status != LastRunStatus::Never
            {
                break view;
            }
            assert!(Instant::now() < deadline, "scheduled run did not settle");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };

        let lines = host.inner.store.read_after(&bound_tid, 0).unwrap();
        let notified_count = lines
            .iter()
            .filter(|l| matches!(l.event, LogEvent::UserNotified(_)))
            .count();
        let suppressed = settled
            .last_run
            .as_ref()
            .and_then(|r| r.notification_suppressed);
        host.shutdown().await;
        (notified_count, suppressed)
    };

    // 1. AllRuns + normal reply -> notified!
    assert_eq!(
        run_case(StoredNotificationPolicy::AllRuns, "Status changed", false).await,
        (1, Some(false))
    );
    // 2. AllRuns + [SILENT] -> still notified (only ImportantUpdates suppresses [SILENT])!
    assert_eq!(
        run_case(StoredNotificationPolicy::AllRuns, "[SILENT]", false).await,
        (1, Some(false))
    );
    // 3. FailedRunsOnly + success -> suppressed!
    assert_eq!(
        run_case(StoredNotificationPolicy::FailedRunsOnly, "All good", false).await,
        (0, Some(true))
    );
    // 4. FailedRunsOnly + failure -> notified!
    assert_eq!(
        run_case(StoredNotificationPolicy::FailedRunsOnly, "[SILENT]", true).await,
        (1, Some(false))
    );
    // 5. ImportantUpdates + [SILENT] -> suppressed!
    assert_eq!(
        run_case(
            StoredNotificationPolicy::ImportantUpdates,
            "[SILENT]",
            false
        )
        .await,
        (0, Some(true))
    );
    // 6. ImportantUpdates + normal reply -> notified!
    assert_eq!(
        run_case(
            StoredNotificationPolicy::ImportantUpdates,
            "Incident detected",
            false
        )
        .await,
        (1, Some(false))
    );
}

#[tokio::test]
async fn unbound_task_picks_enabled_non_codex_provider_and_refuses_zero_providers() {
    use std::collections::BTreeMap;

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use goat2_contracts::ClientFrame;

    // 1. Host with ONLY a non-Codex enabled provider ("claudeAgent") and a live catalog.
    let dir1 = tempfile::tempdir().unwrap();
    let (store1, _) = LaneAStore::open(dir1.path()).unwrap();
    let fake1 = FakeEngine::new(FakeScript {
        auto_finish: true,
        ..FakeScript::default()
    });
    let probe: goat2_contracts::ProviderProbeResult = serde_json::from_value(serde_json::json!({
        "installed": true,
        "version": "1.0",
        "status": "ready",
        "auth": { "status": "authenticated" },
        "models": [{ "slug": "claude-sonnet-4-6", "name": "Sonnet 4.6", "isCustom": false, "isDefault": true }],
        "checkedAt": "2026-12-01T00:00:00Z"
    }))
    .unwrap();
    fake1.set_probe(Ok(probe));
    let host1 = Host::open_with_factories(
        HostOptions::new(
            dir1.path().to_path_buf(),
            1,
            "tok".into(),
            dir1.path().display().to_string(),
        ),
        Arc::new(store1),
        BTreeMap::from([("claudeAgent".to_owned(), Arc::new(fake1) as _)]),
        StallRecorder::open(dir1.path()).unwrap(),
    )
    .unwrap();
    host1.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host1.start(&[]).await.unwrap();
    host1
        .command(ClientFrame::RefreshProviders {
            req_id: "ref-1".into(),
            client_request_id: "ref-1".into(),
            instance_id: None,
            refresh_models: Some(true),
        })
        .await
        .unwrap();

    let task1 = host1
        .scheduled_tasks()
        .create_task(base_interval_request("default", "Non-codex job"))
        .unwrap();
    let outcome = host1
        .scheduled_tasks()
        .run_now(&host1, &task1.scheduled_task_id, None)
        .await
        .unwrap();
    let card = host1
        .inner
        .store
        .card(&goat2_contracts::ThreadId::new(outcome.thread_id.clone()))
        .unwrap();
    assert_eq!(card.engine.provider_instance_id.as_str(), "claudeAgent");
    assert_eq!(card.engine.model_selection.model, "claude-sonnet-4-6");
    assert!(
        outcome
            .task
            .last_run
            .as_ref()
            .and_then(|r| r.dispatched_at.as_ref())
            .is_some()
    );
    host1.shutdown().await;

    // 2. Host with ZERO enabled providers -> fails cleanly (NEVER silently falls back to codex).
    let dir2 = tempfile::tempdir().unwrap();
    let (store2, _) = LaneAStore::open(dir2.path()).unwrap();
    let host2 = Host::open_with_factories(
        HostOptions::new(
            dir2.path().to_path_buf(),
            1,
            "tok".into(),
            dir2.path().display().to_string(),
        ),
        Arc::new(store2),
        BTreeMap::new(),
        StallRecorder::open(dir2.path()).unwrap(),
    )
    .unwrap();
    host2.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host2.start(&[]).await.unwrap();

    let task2 = host2
        .scheduled_tasks()
        .create_task(base_interval_request("default", "No provider job"))
        .unwrap();
    let err = host2
        .scheduled_tasks()
        .run_now(&host2, &task2.scheduled_task_id, None)
        .await
        .unwrap_err();
    assert!(matches!(err, ScheduleError::InvalidRequest(_)), "{err:?}");
    let failed_view = host2
        .scheduled_tasks()
        .get_task_view(&task2.scheduled_task_id)
        .unwrap()
        .unwrap();
    assert_eq!(failed_view.last_run_status, LastRunStatus::Failed);
    let last_run = failed_view.last_run.expect("failed run recorded");
    assert_eq!(last_run.dispatch_status, "failed");
    assert_eq!(last_run.dispatched_at, None);
    assert!(last_run.completed_at.is_some());
    host2.shutdown().await;
}

#[tokio::test]
async fn scheduled_origin_guard_persists_across_restart_blocks_update_and_preserves_human_threads()
{
    use std::time::{Duration, Instant};

    use crate::api::{Caller, ErrorCode, ReportDeliveryMode, SurfaceResult, WsHost};
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use goat2_contracts::{
        ClientFrame, InputAccepted, InputId, InputMode, InputSource, LogEvent, RunFinished, RunId,
        RunOutcome, RunStarted, ThreadId, ThreadKind,
    };

    let dir = tempfile::tempdir().unwrap();
    let t0 = 1_770_000_000_000_i64;
    let (_, clock1) = fixed_clock(t0);

    // Phase 1: open host, record a thread-level descendant AND an input-scoped message on a human thread.
    let (descendant_tid, human_tid, sched_run_id, human_run_id, task_id) = {
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let fake = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        let host = Host::open(
            HostOptions {
                schedule_clock: Some(clock1),
                ..HostOptions::new(
                    dir.path().to_path_buf(),
                    1,
                    "tok".into(),
                    dir.path().display().to_string(),
                )
            },
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();

        let start = |title: &str, key: &str| ClientFrame::StartThread {
            attachments: None,
            machine: None,
            req_id: key.into(),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some(title.into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6-astra".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        };
        let descendant_tid = host
            .command(start("Scheduled descendant", "start-desc"))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        let human_tid = host
            .command(start("Human thread", "start-human"))
            .await
            .unwrap()
            .thread_id
            .unwrap();

        let created = host
            .scheduled_tasks()
            .create_task(base_interval_request("default", "Guard target"))
            .unwrap();

        // Persist thread-level guard for `descendant_tid` (depth 2).
        host.scheduled_tasks()
            .mark_scheduled_descendant_with_depth(descendant_tid.clone(), 2)
            .unwrap();

        // Persist input-scoped guard for a scheduled-origin `thread.send` into `human_tid`.
        let sched_key = "mcp:sched-parent:send:msg-1";
        host.scheduled_tasks()
            .mark_scheduled_input_key(&human_tid, sched_key, 2)
            .unwrap();

        let sched_input_id = InputId::new("in-sched-1");
        let sched_run_id = RunId::new("run-sched-1");
        let human_input_id = InputId::new("in-human-1");
        let human_run_id = RunId::new("run-human-1");
        host.inner
            .store
            .append(
                &human_tid,
                vec![
                    LogEvent::InputAccepted(InputAccepted {
                        input_id: sched_input_id.clone(),
                        from: InputSource::System,
                        text: "automated follow-up".into(),
                        attachments: Vec::new(),
                        mode: InputMode::Followup,
                        starts_run: true,
                        client_request_id: sched_key.to_owned(),
                        kind: None,
                        source: None,
                        request_hash: None,
                        created_by: None,
                        sender_thread_id: None,
                        creation_source: None,
                    }),
                    LogEvent::RunStarted(RunStarted {
                        run_id: sched_run_id.clone(),
                        input_ids: vec![sched_input_id],
                        generation: 1,
                        engine_ref: None,
                    }),
                    LogEvent::RunFinished(RunFinished {
                        run_id: sched_run_id.clone(),
                        outcome: RunOutcome::Completed,
                        reason: None,
                        token_usage: None,
                        stopped_by: None,
                    }),
                    LogEvent::InputAccepted(InputAccepted {
                        input_id: human_input_id.clone(),
                        from: InputSource::User,
                        text: "human follow-up".into(),
                        attachments: Vec::new(),
                        mode: InputMode::Followup,
                        starts_run: true,
                        client_request_id: "user-msg-1".into(),
                        kind: None,
                        source: None,
                        request_hash: None,
                        created_by: None,
                        sender_thread_id: None,
                        creation_source: None,
                    }),
                    LogEvent::RunStarted(RunStarted {
                        run_id: human_run_id.clone(),
                        input_ids: vec![human_input_id],
                        generation: 1,
                        engine_ref: None,
                    }),
                ],
            )
            .unwrap();

        host.shutdown().await;
        (
            descendant_tid,
            human_tid,
            sched_run_id,
            human_run_id,
            created.scheduled_task_id,
        )
    };

    // Phase 2: restart host from the same data_dir and verify SQLite guard persistence + scoping.
    let (_, clock2) = fixed_clock(t0 + 5_000);
    let (store2, _) = LaneAStore::open(dir.path()).unwrap();
    let fake2 = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host2 = Host::open(
        HostOptions {
            schedule_clock: Some(clock2),
            ..HostOptions::new(
                dir.path().to_path_buf(),
                1,
                "tok".into(),
                dir.path().display().to_string(),
            )
        },
        Arc::new(store2),
        Arc::new(fake2.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host2.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host2.start(&[]).await.unwrap();

    // 1. Thread-level scheduled descendant survives host restart with its depth intact.
    assert_eq!(
        host2
            .scheduled_tasks()
            .scheduled_task_origin_depth(&host2, &descendant_tid, &RunId::new("run-after-restart"))
            .await,
        Ok(Some(2))
    );

    // 2. Scheduled input on human thread is recognized as scheduled-origin across restart...
    assert_eq!(
        host2
            .scheduled_tasks()
            .scheduled_task_origin_depth(&host2, &human_tid, &sched_run_id)
            .await,
        Ok(Some(2))
    );
    // ...while the subsequent HUMAN run on that exact same thread is NOT tainted!
    assert_eq!(
        host2
            .scheduled_tasks()
            .scheduled_task_origin_depth(&host2, &human_tid, &human_run_id)
            .await,
        Ok(None)
    );

    // 3. Start an active run on `descendant_tid` and verify `schedule.update` is hard-blocked
    //    with `recursive_schedule_forbidden`.
    host2
        .command(ClientFrame::SendInput {
            req_id: "send-desc".into(),
            client_request_id: "send-desc".into(),
            thread_id: descendant_tid.clone(),
            text: "try updating schedule".into(),
            attachments: None,
            mode: InputMode::Followup,
            workspace_strategy: None,
        })
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let active_run = loop {
        if let Some(rt) = host2.runtime_of(&descendant_tid)
            && let Some(run_id) = rt.active_run
        {
            break (run_id, rt.process_generation);
        }
        assert!(Instant::now() < deadline, "descendant turn did not start");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let caller = Caller {
        thread_id: descendant_tid.clone(),
        run_id: active_run.0,
        process_generation: active_run.1,
        kind: ThreadKind::User,
    };
    for path in ["schedule.create", "schedule.update", "schedule.run"] {
        let res = super::gate::fence_and_authorize_schedule_write(
            &host2,
            &caller,
            path,
            Some(&task_id),
            true,
        )
        .await;
        match res {
            Err(SurfaceResult::Error { error }) => {
                assert_eq!(error.code, ErrorCode::PermissionDenied, "path={path}");
                assert_eq!(error.reason, "recursive_schedule_forbidden", "path={path}");
                if path == "schedule.update" {
                    assert!(
                        error.message.contains("update"),
                        "expected 'update' verb in message: {}",
                        error.message
                    );
                }
            }
            other => panic!("expected recursive_schedule_forbidden for {path}, got {other:?}"),
        }
    }

    // 4. Remote Pen 2 `LaunchThread` and `SendThread` wire compatibility + receiver persistence.
    use crate::mcp::remote_dispatch::{
        PeerRpcBody, PeerRpcRequest, RemoteWorkKind, handle_peer_rpc,
    };
    use crate::ws::peer::Peer;

    let legacy_launch = PeerRpcRequest {
        req_id: "r-legacy".into(),
        body: PeerRpcBody::LaunchThread {
            caller_thread_id: ThreadId::new("origin-t"),
            caller_runtime_mode: RuntimeMode::FullAccess,
            correlation_id: "corr-legacy".into(),
            work_kind: RemoteWorkKind::Launch,
            title: "Normal Remote".into(),
            project_id: None,
            cwd: Some("/tmp".into()),
            scratch: Some(true),
            model_selection: None,
            fallback_model_selection: None,
            runtime_mode: None,
            workspace_strategy: None,
            message: None,
            notify_on_completion: false,
            report_delivery: ReportDeliveryMode::None,
            client_request_id: None,
            caller_thread_title: None,
            launched_by: None,
            scheduled_origin: None,
            scheduled_origin_depth: None,
        },
    };
    let legacy_json = serde_json::to_value(&legacy_launch).unwrap();
    assert!(legacy_json["body"].get("scheduledOrigin").is_none());
    assert!(legacy_json["body"].get("scheduledOriginDepth").is_none());

    let peer = Peer {
        node_id: "peer-sched".into(),
        name: "Peer Sched".into(),
    };
    let sched_launch = PeerRpcRequest {
        req_id: "r-sched".into(),
        body: PeerRpcBody::LaunchThread {
            caller_thread_id: ThreadId::new("origin-sched"),
            caller_runtime_mode: RuntimeMode::FullAccess,
            correlation_id: "corr-sched".into(),
            work_kind: RemoteWorkKind::Launch,
            title: "Remote Scheduled Child".into(),
            project_id: None,
            cwd: Some("/tmp".into()),
            scratch: Some(true),
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6-astra".into(),
                options: None,
            }),
            fallback_model_selection: None,
            runtime_mode: Some(RuntimeMode::FullAccess),
            workspace_strategy: None,
            message: None,
            notify_on_completion: false,
            report_delivery: ReportDeliveryMode::None,
            client_request_id: None,
            caller_thread_title: None,
            launched_by: None,
            scheduled_origin: Some(true),
            scheduled_origin_depth: Some(3),
        },
    };
    let resp = handle_peer_rpc(&host2, &peer, sched_launch).await;
    assert!(resp.ok, "remote launch failed: {resp:?}");
    let remote_tid = ThreadId::new(
        resp.value.unwrap()["threadId"]
            .as_str()
            .expect("threadId")
            .to_owned(),
    );
    assert_eq!(
        host2
            .scheduled_tasks()
            .scheduled_task_origin_depth(&host2, &remote_tid, &RunId::new("any-run"))
            .await,
        Ok(Some(3))
    );

    host2.shutdown().await;
}

#[test]
fn silent_reply_handles_punctuation_and_rejects_false_positives() {
    use super::runner::is_silent_reply;
    assert!(is_silent_reply("[SILENT]"));
    assert!(is_silent_reply("  [SILENT]  "));
    assert!(is_silent_reply("[SILENT]: nothing to report"));
    assert!(is_silent_reply("[SILENT]."));
    assert!(is_silent_reply("[SILENT] - no updates"));
    assert!(!is_silent_reply("[SILENTLY] ok"));
    assert!(!is_silent_reply("Not [SILENT]"));
}
