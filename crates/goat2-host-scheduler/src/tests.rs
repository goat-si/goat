use crate::runner::ServiceRunnerTestExt as _;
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
        ..Default::default()
    }
}

#[test]
fn webhook_firing_ids_remain_scheduled_origins_after_restart() {
    assert!(super::is_scheduled_firing_id("fire_interval"));
    assert!(super::is_scheduled_firing_id("whdel-delivery"));
    assert!(!super::is_scheduled_firing_id("user-input"));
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
                capture_mode: None,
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
fn scheduled_threads_inherit_ordinary_preferences_only() {
    let dir = tempfile::tempdir().unwrap();
    let (_, clock) = fixed_clock(1_796_153_400_000);
    let service = ScheduledTaskService::open(dir.path(), Some(clock)).unwrap();
    let mut request = base_interval_request("project", "Check changes");
    request.creator_model_selection = Some(
        serde_json::from_value(serde_json::json!({
            "instanceId": "local", "model": "m", "options": [
                {"id": "reasoningEffort", "value": "high"},
                {"id": "persistenceMode", "value": true}
            ]
        }))
        .unwrap(),
    );
    let created = service.create_task(request).unwrap();
    let saved = service
        .get_task(&created.scheduled_task_id)
        .unwrap()
        .unwrap();
    let options = saved.creator_model_selection.unwrap().options.unwrap();
    assert_eq!(
        serde_json::to_value(options).unwrap(),
        serde_json::json!([{"id":"reasoningEffort", "value":"high"}])
    );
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
            gate_script: None,
            gate_timeout_ms: None,
            webhook_routing: None,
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
                    scheme: None,
                }),
                max_delivery_age_minutes: Some(15),
                dedupe: None,
                filters: Some(vec![StoredWebhookFilter {
                    path: "action".to_owned(),
                    op: StoredWebhookFilterOp::Equals,
                    value: Some(serde_json::json!("opened")),
                }]),
                allow_checks_without_pull_request: Some(false),
                capture_mode: None,
            },
            notification_policy: StoredNotificationPolicy::FailedRunsOnly,
            webhook_secret: Some(raw_secret.to_owned()),
            webhook_signature_secret_ref: Some("secret_ref_gh".to_owned()),
            creator_model_selection: None,
            creator_runtime_mode: None,
            creator_cwd: None,
            creator_project_id: None,
            starts_at_ms: None,
            expires_at_ms: None,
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
                capture_mode: None,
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
            capture_mode: None,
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
            gate_script: None,
            gate_timeout_ms: None,
            webhook_routing: None,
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
                capture_mode: None,
            },
            notification_policy: StoredNotificationPolicy::AllRuns,
            webhook_secret: None,
            webhook_signature_secret_ref: None,
            creator_model_selection: None,
            creator_runtime_mode: None,
            creator_cwd: None,
            creator_project_id: None,
            starts_at_ms: None,
            expires_at_ms: None,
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
        creator_project_id: None,
        gate_script: None,
        gate_timeout_ms: None,
        timing: Default::default(),
        created_at_ms: t0,
        updated_at_ms: t0,
        starts_at_ms: None,
        expires_at_ms: None,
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
            nothing_to_do: None,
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
            gate_script: None,
            gate_timeout_ms: None,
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
            creator_project_id: None,
            timing: Default::default(),
            created_at_ms: t0,
            updated_at_ms: t0,
            starts_at_ms: None,
            expires_at_ms: None,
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
            nothing_to_do: None,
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
            gate_script: None,
            gate_timeout_ms: None,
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
            creator_project_id: None,
            timing: Default::default(),
            created_at_ms: t0,
            updated_at_ms: t0,
            starts_at_ms: None,
            expires_at_ms: None,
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
fn claim_due_tasks_enforces_half_period_catch_up_grace_window() {
    let mut store = ScheduleStore::open_in_memory().unwrap();
    let t0 = 1_796_153_400_000_i64;
    let due_at = t0 + 60_000;

    let make_task = |id: &str, every_ms: u64, next_run_at_ms: i64| super::TaskRecord {
        id: id.to_owned(),
        project_id: "proj_1".to_owned(),
        title: id.to_owned(),
        prompt: "Ping".to_owned(),
        enabled: true,
        bound_thread_id: None,
        fresh_session: false,
        schedule: StoredSchedule::Interval { every_ms },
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
        creator_project_id: None,
        gate_script: None,
        gate_timeout_ms: None,
        timing: Default::default(),
        created_at_ms: t0,
        updated_at_ms: t0,
        starts_at_ms: None,
        expires_at_ms: None,
    };

    // Task A: due at t0 + 60_000 with every_ms = 60_000 -> grace = 30_000.
    // Overdue by exactly 30_000 -> MUST fire.
    store
        .insert_task(&make_task("sched_within", 60_000, due_at))
        .unwrap();
    // Task B: due at t0 + 60_000 with every_ms = 60_000 -> grace = 30_000.
    // Make it due 1 ms earlier so at due_at + 30_000 it is overdue by 30_001 -> MUST skip and advance.
    store
        .insert_task(&make_task("sched_stale", 60_000, due_at - 1))
        .unwrap();

    let now = due_at + 30_000;
    let claimed = store.claim_due_tasks(now).unwrap();
    let ids: Vec<&str> = claimed.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec!["sched_within"]);

    // Both tasks had next_run_at_ms advanced forward in SQLite.
    let within = store.get_task("sched_within").unwrap().unwrap();
    assert_eq!(within.next_run_at_ms, Some(now + 60_000));
    let stale = store.get_task("sched_stale").unwrap().unwrap();
    assert_eq!(stale.next_run_at_ms, Some(now + 60_000));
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
        nothing_to_do: None,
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
    use super::quiet::{is_silent_reply, should_notify_for_run};

    assert!(is_silent_reply("[SILENT]"));
    assert!(is_silent_reply("  [SILENT]\n"));
    assert!(is_silent_reply("[SILENT] nothing changed"));
    assert!(!is_silent_reply("[SILENTLY] changed"));
    assert!(!is_silent_reply("All systems nominal"));

    // AllRuns: notifies on every run except a successful [SILENT] one (W3-Routines S3a).
    assert!(should_notify_for_run(
        StoredNotificationPolicy::AllRuns,
        true,
        Some("Build green")
    ));
    assert!(!should_notify_for_run(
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
    // ImportantUpdates honors a final standalone DONT_NOTIFY decision on success only (#4885).
    let dont_notify = "Checked the queue.\n<decision>DONT_NOTIFY</decision>";
    assert!(!should_notify_for_run(
        StoredNotificationPolicy::ImportantUpdates,
        true,
        Some(dont_notify)
    ));
    assert!(should_notify_for_run(
        StoredNotificationPolicy::ImportantUpdates,
        false,
        Some(dont_notify)
    ));
    assert!(should_notify_for_run(
        StoredNotificationPolicy::AllRuns,
        true,
        Some(dont_notify)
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

    let run_case = async |policy: StoredNotificationPolicy, reply: &str, fail: bool| {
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
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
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

        let lines = host.store().read_after(&bound_tid, 0).unwrap();
        let notifications: Vec<_> = lines
            .iter()
            .filter_map(|line| match &line.event {
                LogEvent::UserNotified(n) => Some(n),
                _ => None,
            })
            .collect();
        let notified_count = notifications.len();
        if !fail && notified_count == 1 {
            let result = notifications[0];
            assert_eq!(result.kind, goat2_contracts::NotifyKind::Result);
            assert_eq!(
                result.source,
                Some(goat2_contracts::NotificationSource::Fallback)
            );
            assert_eq!(result.text, reply.chars().take(400).collect::<String>());
        }
        let suppressed = settled
            .last_run
            .as_ref()
            .and_then(|r| r.notification_suppressed);
        host.shutdown().await;
        (notified_count, suppressed)
    };

    // 1. AllRuns + normal reply -> notified!
    assert_eq!(
        run_case(
            StoredNotificationPolicy::AllRuns,
            "Status changed. ".repeat(30).as_str(),
            false
        )
        .await,
        (1, Some(false))
    );
    // 2. AllRuns + [SILENT] -> suppressed: a silent run tells no one under any policy.
    assert_eq!(
        run_case(StoredNotificationPolicy::AllRuns, "[SILENT]", false).await,
        (0, Some(true))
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
            cwd: None,
            req_id: "ref-1".into(),
            client_request_id: "ref-1".into(),
            instance_id: None,
            refresh_models: Some(true),
            machine: None,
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
        .store()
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
async fn fresh_headless_unbound_task_waits_for_providers_and_picks_ready_claude_over_missing_codex()
{
    use std::collections::BTreeMap;

    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    // 1. Fresh headless host: codex is missing/disabled, claudeAgent is installed & ready.
    //    No RefreshProviders command is ever sent before the scheduled task runs.
    let dir1 = tempfile::tempdir().unwrap();
    let (store1, _) = LaneAStore::open(dir1.path()).unwrap();
    let fake_codex = FakeEngine::new(FakeScript {
        auto_finish: true,
        ..FakeScript::default()
    });
    let missing_codex_probe: goat2_contracts::ProviderProbeResult =
        serde_json::from_value(serde_json::json!({
            "installed": false,
            "status": "disabled",
            "auth": { "status": "unknown" },
            "models": [],
            "checkedAt": "2026-12-13T00:00:00Z"
        }))
        .unwrap();
    fake_codex.set_probe(Ok(missing_codex_probe.clone()));

    let fake_claude = FakeEngine::new(FakeScript {
        auto_finish: true,
        ..FakeScript::default()
    });
    let ready_claude_probe: goat2_contracts::ProviderProbeResult =
        serde_json::from_value(serde_json::json!({
            "installed": true,
            "version": "1.0",
            "status": "ready",
            "auth": { "status": "authenticated" },
            "models": [{ "slug": "claude-sonnet-4-6", "name": "Sonnet 4.6", "isCustom": false, "isDefault": true }],
            "checkedAt": "2026-12-13T00:00:00Z"
        }))
        .unwrap();
    fake_claude.set_probe(Ok(ready_claude_probe));

    let host1 = Host::open_with_factories(
        HostOptions::new(
            dir1.path().to_path_buf(),
            1,
            "tok".into(),
            dir1.path().display().to_string(),
        ),
        Arc::new(store1),
        BTreeMap::from([
            ("codex".to_owned(), Arc::new(fake_codex) as _),
            ("claudeAgent".to_owned(), Arc::new(fake_claude) as _),
        ]),
        StallRecorder::open(dir1.path()).unwrap(),
    )
    .unwrap();
    host1.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host1.start(&[]).await.unwrap();

    let task1 = host1
        .scheduled_tasks()
        .create_task(base_interval_request("default", "Headless server job"))
        .unwrap();
    let outcome = host1
        .scheduled_tasks()
        .run_now(&host1, &task1.scheduled_task_id, None)
        .await
        .unwrap();
    let card = host1
        .store()
        .card(&goat2_contracts::ThreadId::new(outcome.thread_id.clone()))
        .unwrap();
    assert_eq!(card.engine.provider_instance_id.as_str(), "claudeAgent");
    assert_eq!(card.engine.model_selection.model, "claude-sonnet-4-6");
    host1.shutdown().await;

    // 2. Fresh headless host where ONLY missing/disabled codex is registered -> fails cleanly
    //    without creating a thread.
    let dir2 = tempfile::tempdir().unwrap();
    let (store2, _) = LaneAStore::open(dir2.path()).unwrap();
    let fake_codex_only = FakeEngine::new(FakeScript {
        auto_finish: true,
        ..FakeScript::default()
    });
    fake_codex_only.set_probe(Ok(missing_codex_probe));
    let host2 = Host::open_with_factories(
        HostOptions::new(
            dir2.path().to_path_buf(),
            1,
            "tok".into(),
            dir2.path().display().to_string(),
        ),
        Arc::new(store2),
        BTreeMap::from([("codex".to_owned(), Arc::new(fake_codex_only) as _)]),
        StallRecorder::open(dir2.path()).unwrap(),
    )
    .unwrap();
    host2.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host2.start(&[]).await.unwrap();
    let cards_before = host2.store().card_count();

    let task2 = host2
        .scheduled_tasks()
        .create_task(base_interval_request("default", "Missing codex only job"))
        .unwrap();
    let err = host2
        .scheduled_tasks()
        .run_now(&host2, &task2.scheduled_task_id, None)
        .await
        .unwrap_err();
    assert!(matches!(err, ScheduleError::InvalidRequest(_)), "{err:?}");
    assert_eq!(
        host2.store().card_count(),
        cards_before,
        "failed provider resolution must not create a thread"
    );
    host2.shutdown().await;
}

#[tokio::test]
async fn manual_run_now_coalesces_unstarted_firing_behind_busy_bound_thread() {
    use std::time::{Duration, Instant};

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use goat2_contracts::{ClientFrame, LogEvent, ThreadKind};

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

    // Start a bound thread with an active initial turn so it is busy.
    let bound_tid = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "start-busy".into(),
            client_request_id: "start-busy".into(),
            kind: ThreadKind::User,
            title: Some("Coordinator inbox".into()),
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
            text: Some("Initial busy turn".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();

    let count_started_runs = || {
        host.store()
            .read_after(&bound_tid, 0)
            .unwrap()
            .iter()
            .filter(|l| matches!(l.event, LogEvent::RunStarted(_)))
            .count()
    };
    let wait_for_active_turn = |expected_turn_count: usize| {
        let fake = fake.clone();
        let store = host.store().clone();
        let tid = bound_tid.clone();
        async move {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let started = store
                    .read_after(&tid, 0)
                    .unwrap()
                    .iter()
                    .filter(|l| matches!(l.event, LogEvent::RunStarted(_)))
                    .count();
                if fake.active_turn(&tid).is_some() && started >= expected_turn_count {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "expected turn {expected_turn_count} to start"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    };
    wait_for_active_turn(1).await;

    let mut req = base_interval_request("default", "Inbox check");
    req.prompt = "Check inbox for new lane reports".to_owned();
    req.bound_thread_id = Some(bound_tid.as_str().to_owned());
    let task_a = host.scheduled_tasks().create_task(req).unwrap();

    // Fire run_now three times sequentially against the busy bound thread -> coalesces into one.
    let first = host
        .scheduled_tasks()
        .run_now(&host, &task_a.scheduled_task_id, None)
        .await
        .unwrap();
    let second = host
        .scheduled_tasks()
        .run_now(&host, &task_a.scheduled_task_id, None)
        .await
        .unwrap();
    let third = host
        .scheduled_tasks()
        .run_now(&host, &task_a.scheduled_task_id, None)
        .await
        .unwrap();

    assert_eq!(first.dispatch_status, "accepted");
    assert_eq!(second.dispatch_status, "accepted");
    assert_eq!(third.dispatch_status, "accepted");
    assert_eq!(second.firing_id, first.firing_id);
    assert_eq!(third.firing_id, first.firing_id);
    assert_eq!(first.run_id, None);
    assert_eq!(second.run_id, None);
    assert_eq!(third.run_id, None);
    assert_eq!(third.task.run_count, 1);
    assert_eq!(third.task.recent_runs.len(), 1);
    let fold = host.store().fold(&bound_tid).unwrap();
    assert_eq!(fold.queued_inputs.len(), 1);

    // Different task bound to the same busy thread must NOT coalesce into task_a.
    let mut req_b = base_interval_request("default", "Other check");
    req_b.prompt = "Check inbox for new lane reports".to_owned();
    req_b.bound_thread_id = Some(bound_tid.as_str().to_owned());
    let task_b = host.scheduled_tasks().create_task(req_b).unwrap();
    let other = host
        .scheduled_tasks()
        .run_now(&host, &task_b.scheduled_task_id, None)
        .await
        .unwrap();
    assert_ne!(other.firing_id, first.firing_id);
    let fold = host.store().fold(&bound_tid).unwrap();
    assert_eq!(fold.queued_inputs.len(), 2);

    // Cancel task_b's queued input so only task_a's single coalesced firing runs next.
    let task_b_input_id = fold.queued_inputs[1].input_id.clone();
    host.command(ClientFrame::CancelQueued {
        req_id: "cancel-b".into(),
        client_request_id: "cancel-b".into(),
        machine: None,
        thread_id: bound_tid.clone(),
        input_id: task_b_input_id,
        expected_queue_revision: None,
    })
    .await
    .unwrap();

    // Finish the initial busy turn -> task_a's single coalesced firing starts.
    assert!(fake.finish_turn(&bound_tid, "initial done"));
    wait_for_active_turn(2).await;

    // Now that first firing is actively running (not unstarted), a new run_now must queue a fresh
    // firing behind it, and a repeat while that second firing is still queued coalesces into it.
    let fourth = host
        .scheduled_tasks()
        .run_now(&host, &task_a.scheduled_task_id, None)
        .await
        .unwrap();
    let fifth = host
        .scheduled_tasks()
        .run_now(&host, &task_a.scheduled_task_id, None)
        .await
        .unwrap();
    assert_ne!(fourth.firing_id, first.firing_id);
    assert_eq!(fifth.firing_id, fourth.firing_id);
    assert_eq!(fifth.task.run_count, 2);

    // Editing task_a's prompt while fourth is queued must NOT coalesce into the outdated prompt.
    host.scheduled_tasks()
        .update_task(UpdateTaskRequest {
            id: task_a.scheduled_task_id.clone(),
            prompt: Some("Updated inbox prompt".to_owned()),
            ..Default::default()
        })
        .unwrap();
    let sixth = host
        .scheduled_tasks()
        .run_now(&host, &task_a.scheduled_task_id, None)
        .await
        .unwrap();
    assert_ne!(sixth.firing_id, fourth.firing_id);
    assert_eq!(sixth.task.run_count, 3);

    // Finish firing #1 (turn 2), firing #2 (turn 3), and firing #3 (turn 4).
    assert!(fake.finish_turn(&bound_tid, "run 1 done"));
    wait_for_active_turn(3).await;
    assert!(fake.finish_turn(&bound_tid, "run 2 done"));
    wait_for_active_turn(4).await;
    assert!(fake.finish_turn(&bound_tid, "run 3 done"));

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let view = host
            .scheduled_tasks()
            .get_task_view(&task_a.scheduled_task_id)
            .unwrap()
            .unwrap();
        if view.last_run_status == LastRunStatus::Succeeded
            && fake.active_turn(&bound_tid).is_none()
        {
            break;
        }
        assert!(Instant::now() < deadline, "scheduled runs did not settle");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let lines = host.store().read_after(&bound_tid, 0).unwrap();
    let accepted_task_a: Vec<String> = lines
        .iter()
        .filter_map(|l| match &l.event {
            LogEvent::InputAccepted(i)
                if i.client_request_id == first.firing_id
                    || i.client_request_id == fourth.firing_id
                    || i.client_request_id == sixth.firing_id =>
            {
                Some(i.client_request_id.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        accepted_task_a,
        vec![first.firing_id, fourth.firing_id, sixth.firing_id]
    );
    assert_eq!(count_started_runs(), 4);
    host.shutdown().await;
}

#[tokio::test]
async fn concurrent_manual_run_now_burst_coalesces_on_busy_bound_thread() {
    use std::time::{Duration, Instant};

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use goat2_contracts::{ClientFrame, LogEvent, ThreadKind};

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
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "start-concurrent".into(),
            client_request_id: "start-concurrent".into(),
            kind: ThreadKind::User,
            title: Some("Concurrent inbox".into()),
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
            text: Some("Busy".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    while fake.active_turn(&bound_tid).is_none() {
        assert!(Instant::now() < deadline, "busy turn did not start");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let mut req = base_interval_request("default", "Concurrent inbox check");
    req.bound_thread_id = Some(bound_tid.as_str().to_owned());
    let task = host.scheduled_tasks().create_task(req).unwrap();

    let svc = host.scheduled_tasks();
    let (r1, r2, r3) = tokio::join!(
        svc.run_now(&host, &task.scheduled_task_id, None),
        svc.run_now(&host, &task.scheduled_task_id, None),
        svc.run_now(&host, &task.scheduled_task_id, None),
    );
    let o1 = r1.unwrap();
    let o2 = r2.unwrap();
    let o3 = r3.unwrap();
    assert_eq!(o1.firing_id, o2.firing_id);
    assert_eq!(o1.firing_id, o3.firing_id);
    assert_eq!(
        host.store().fold(&bound_tid).unwrap().queued_inputs.len(),
        1
    );
    let view = svc.get_task_view(&task.scheduled_task_id).unwrap().unwrap();
    assert_eq!(view.run_count, 1);

    // Finish busy turn, then confirm exactly one scheduled turn runs.
    assert!(fake.finish_turn(&bound_tid, "busy done"));
    let count_runs = || {
        host.store()
            .read_after(&bound_tid, 0)
            .unwrap()
            .iter()
            .filter(|l| matches!(l.event, LogEvent::RunStarted(_)))
            .count()
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while count_runs() < 2 || fake.active_turn(&bound_tid).is_none() {
        assert!(Instant::now() < deadline, "coalesced turn did not start");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(fake.finish_turn(&bound_tid, "scheduled done"));
    let deadline = Instant::now() + Duration::from_secs(10);
    while fake.active_turn(&bound_tid).is_some() {
        assert!(Instant::now() < deadline, "scheduled turn did not finish");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(count_runs(), 2);
    host.shutdown().await;
}

#[tokio::test]
async fn manual_run_now_dispatches_fresh_after_cancel_or_edit_and_wakes_on_shutdown() {
    use std::time::{Duration, Instant};

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use goat2_contracts::{ClientFrame, ThreadKind};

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
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "start-edge".into(),
            client_request_id: "start-edge".into(),
            kind: ThreadKind::User,
            title: Some("Edge cases".into()),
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
            text: Some("Busy".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    while fake.active_turn(&bound_tid).is_none() {
        assert!(Instant::now() < deadline, "busy turn did not start");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let mut req = base_interval_request("default", "Edge check");
    req.prompt = "Check edge queue".to_owned();
    req.bound_thread_id = Some(bound_tid.as_str().to_owned());
    let task = host.scheduled_tasks().create_task(req).unwrap();

    // 1. Queue firing #1, cancel it for the SAME task, then run_now -> must dispatch firing #2.
    let f1 = host
        .scheduled_tasks()
        .run_now(&host, &task.scheduled_task_id, None)
        .await
        .unwrap();
    let in1 = host.store().fold(&bound_tid).unwrap().queued_inputs[0]
        .input_id
        .clone();
    host.command(ClientFrame::CancelQueued {
        req_id: "cancel-self".into(),
        client_request_id: "cancel-self".into(),
        machine: None,
        thread_id: bound_tid.clone(),
        input_id: in1,
        expected_queue_revision: None,
    })
    .await
    .unwrap();
    let f2 = host
        .scheduled_tasks()
        .run_now(&host, &task.scheduled_task_id, None)
        .await
        .unwrap();
    assert_ne!(f2.firing_id, f1.firing_id);

    // 2. Edit the queued input's text in place -> next run_now must NOT coalesce into edited text.
    let in2 = host.store().fold(&bound_tid).unwrap().queued_inputs[0]
        .input_id
        .clone();
    host.command(ClientFrame::EditQueued {
        req_id: "edit-self".into(),
        client_request_id: "edit-self".into(),
        machine: None,
        thread_id: bound_tid.clone(),
        input_id: in2,
        text: "Edited queued text".into(),
        expected_queue_revision: None,
    })
    .await
    .unwrap();
    let f3 = host
        .scheduled_tasks()
        .run_now(&host, &task.scheduled_task_id, None)
        .await
        .unwrap();
    assert_ne!(f3.firing_id, f2.firing_id);
    assert_eq!(
        host.store().fold(&bound_tid).unwrap().queued_inputs.len(),
        2
    );

    // 3. Stalled dispatch guard + host.shutdown(): waiter must wake immediately on shutdown
    // WITHOUT waiting for the stalled guard to drop.
    let stalled_guard = host
        .scheduled_tasks()
        .acquire_dispatch_guard_for_test(&task.scheduled_task_id);
    let waiter_host = host.clone();
    let waiter_task_id = task.scheduled_task_id.clone();
    let waiter = tokio::spawn(async move {
        waiter_host
            .scheduled_tasks()
            .run_now(&waiter_host, &waiter_task_id, None)
            .await
    });
    // Let the waiter enter the wait state on `dispatch_done`.
    tokio::time::sleep(Duration::from_millis(30)).await;
    host.shutdown().await;
    let err = tokio::time::timeout(Duration::from_secs(3), waiter)
        .await
        .expect("run_now waiter must wake promptly on shutdown even while guard is held")
        .unwrap()
        .unwrap_err();
    assert!(matches!(err, ScheduleError::Internal(_)), "{err:?}");
    drop(stalled_guard);
}

/// What a bot wrote to itself is never sent as the result of its scheduled run.
#[test]
fn a_scheduled_run_reply_is_never_a_working_note() {
    use crate::store::ThreadStore;
    use crate::test_store::{Counting, created};
    use goat2_contracts::{
        AssistantMessagePhase, ItemCompleted, ItemId, LogEvent, RunFinished, RunId, RunOutcome,
        RunStarted, ThreadId, TurnItemBody,
    };

    let dir = tempfile::tempdir().unwrap();
    let store = Counting::open(dir.path());
    let thread = ThreadId::new("thr_sched_note");
    store.create(&thread, created()).unwrap();
    let leak = "::browser-complete{title=\"Checked browser availability only\"}";
    let said = |run: &str, id: &str, text: &str, said_as: Option<AssistantMessagePhase>| {
        let mut item = crate::engine::fake::assistant_item(&thread, &ItemId::new(id), "turn", text);
        if let TurnItemBody::AssistantMessage { phase, .. } = &mut item.body {
            *phase = said_as;
        }
        LogEvent::ItemCompleted(Box::new(ItemCompleted {
            run_id: RunId::new(run),
            item,
            engine_locator: None,
            blob: None,
            full_item: None,
        }))
    };
    let started = |run: &str| {
        LogEvent::RunStarted(RunStarted {
            run_id: RunId::new(run),
            input_ids: vec![],
            generation: 1,
            engine_ref: None,
        })
    };
    let finished = |run: &str| {
        LogEvent::RunFinished(RunFinished {
            run_id: RunId::new(run),
            outcome: RunOutcome::Completed,
            stopped_by: None,
            reason: None,
            token_usage: None,
            model_unavailable: None,
        })
    };
    let note = Some(AssistantMessagePhase::Commentary);
    store
        .append(
            &thread,
            vec![
                started("r_notes"),
                said("r_notes", "n1", "Reading the journal.", note.clone()),
                said("r_notes", "n2", leak, None),
                finished("r_notes"),
                started("r_answer"),
                said("r_answer", "a1", &format!("It is free.\n{leak}"), None),
                said("r_answer", "a2", "Checking once more.", note),
                finished("r_answer"),
            ],
        )
        .unwrap();
    let reply =
        |run: &str| super::runner::run_reply_and_notified(&store, &thread, &RunId::new(run)).0;
    assert_eq!(reply("r_notes"), None);
    assert_eq!(reply("r_answer").as_deref(), Some("It is free."));
}

/// P1-03.7 (c), upstream t3code `88df74df7a` #48256: the reply of a finished scheduled run is read
/// back to that run's start, never through the bound thread's whole history.
#[test]
fn a_scheduled_run_reply_is_read_from_the_run_alone() {
    use crate::store::ThreadStore;
    use crate::test_store::{Counting, created, filler};
    use goat2_contracts::{
        ItemCompleted, ItemId, LogEvent, NotifyKind, RunFinished, RunId, RunOutcome, RunStarted,
        ThreadId, UserNotified,
    };

    let dir = tempfile::tempdir().unwrap();
    let store = Counting::open(dir.path());
    let thread = ThreadId::new("thr_sched_reply");
    let started = |run: &str| {
        LogEvent::RunStarted(RunStarted {
            run_id: RunId::new(run),
            input_ids: vec![],
            generation: 1,
            engine_ref: None,
        })
    };
    let reply = |run: &str, id: &str, text: &str| {
        let item = crate::engine::fake::assistant_item(&thread, &ItemId::new(id), "turn", text);
        LogEvent::ItemCompleted(Box::new(ItemCompleted {
            run_id: RunId::new(run),
            item,
            engine_locator: None,
            blob: None,
            full_item: None,
        }))
    };
    let notified = |run: &str| {
        LogEvent::UserNotified(UserNotified {
            work: None,
            stall: None,
            webhook: None,
            run_id: Some(RunId::new(run)),
            kind: NotifyKind::Result,
            text: "done".into(),
            source: None,
        })
    };
    store.create(&thread, created()).unwrap();
    let finished = |run: &str| {
        LogEvent::RunFinished(RunFinished {
            run_id: RunId::new(run),
            outcome: RunOutcome::Completed,
            stopped_by: None,
            reason: None,
            token_usage: None,
            model_unavailable: None,
        })
    };
    store
        .append(
            &thread,
            vec![
                started("r_old"),
                reply("r_old", "i_old", "old"),
                finished("r_old"),
                notified("r_old"),
            ],
        )
        .unwrap();
    for chunk in filler(2_000).chunks(200) {
        store.append(&thread, chunk.to_vec()).unwrap();
    }
    store
        .append(
            &thread,
            vec![started("r_new"), reply("r_new", "i_1", "first")],
        )
        .unwrap();
    store.append(&thread, filler(10)).unwrap();
    store
        .append(
            &thread,
            vec![
                reply("r_new", "i_2", "last"),
                finished("r_new"),
                notified("r_new"),
            ],
        )
        .unwrap();
    store.append(&thread, filler(5)).unwrap();

    store.take_read();
    assert_eq!(
        super::runner::run_reply_and_notified(&store, &thread, &RunId::new("r_new")),
        (Some("last".to_owned()), true)
    );
    let read = store.take_read();
    assert!(
        read <= 300,
        "the newest run's reply read {read} lines of a 2,000-line thread"
    );
    assert_eq!(
        super::runner::run_reply_and_notified(&store, &thread, &RunId::new("r_old")),
        (Some("old".to_owned()), true)
    );
    assert_eq!(
        super::runner::run_reply_and_notified(&store, &thread, &RunId::new("r_gone")),
        (None, false)
    );
}
