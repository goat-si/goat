use super::*;
use crate::scheduled_tasks::ScheduleStore;

fn task(id: &str, created_at_ms: i64) -> TaskRecord {
    TaskRecord {
        id: id.into(),
        project_id: "project".into(),
        title: "Portable hook".into(),
        prompt: "Handle a delivery".into(),
        enabled: true,
        bound_thread_id: Some("thr_source".into()),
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
        next_run_at_ms: None,
        last_run_status: LastRunStatus::Succeeded,
        last_run: None,
        recent_runs: Vec::new(),
        last_run_error: None,
        run_count: 2,
        last_run_at_ms: Some(1_000),
        webhook_token: Some("opaque-task-token".into()),
        webhook_secret_digest: Some("digest".into()),
        webhook_signature_secret_ref: Some("external/reference".into()),
        creator_model_selection: None,
        creator_runtime_mode: None,
        creator_cwd: None,
        gate_script: None,
        gate_timeout_ms: None,
        timing: StoredTiming::default(),
        created_at_ms,
        updated_at_ms: 2_000,
    }
}

fn delivery(id: &str, task_id: &str) -> WebhookDeliveryRecord {
    WebhookDeliveryRecord {
        id: id.into(),
        task_id: task_id.into(),
        received_at_ms: 3_000,
        method: "POST".into(),
        content_type: None,
        body_bytes: 17,
        outcome: "pending".into(),
        signature_verified: true,
        pending_window: Some(true),
        firing_accepted: Some(false),
        missing_fields: Vec::new(),
        error: None,
        request: None,
    }
}

fn store(dir: &Path) -> ScheduleStore {
    ScheduleStore::open(dir).expect("open scheduled task store")
}

#[test]
fn snapshot_round_trip_import_activation_and_source_retire() {
    let temp = tempfile::tempdir().unwrap();
    let source_dir = temp.path().join("source");
    let target_dir = temp.path().join("target");
    let mut source = store(&source_dir);
    source.insert_task(&task("hook", 100)).unwrap();
    let mut record = delivery("delivery-1", "hook");
    source.intake_webhook(&record).unwrap();
    source.finish_webhook(&record.id, true, None).unwrap();
    record.outcome = "accepted".into();
    record.pending_window = Some(false);
    record.firing_accepted = Some(true);

    let snapshot = snapshot_webhook_task(&source_dir, "hook").unwrap().unwrap();
    assert_eq!(snapshot.deliveries, vec![record]);
    assert_eq!(snapshot.admissions.len(), 1);
    let json = serde_json::to_string(&snapshot).unwrap();
    assert!(json.contains("external/reference"));
    let decoded: WebhookTaskSnapshot = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, snapshot);

    let _target = store(&target_dir);
    import_webhook_task(&target_dir, &decoded).unwrap();
    import_webhook_task(&target_dir, &decoded).expect("identical import is idempotent");
    let imported = snapshot_webhook_task(&target_dir, "hook").unwrap().unwrap();
    assert!(!imported.task.enabled);
    assert_eq!(imported.task.next_run_at_ms, None);
    assert_eq!(imported.admissions, snapshot.admissions);
    assert_eq!(imported.deliveries, snapshot.deliveries);
    activate_imported_webhook_task(&target_dir, "hook").unwrap();
    activate_imported_webhook_task(&target_dir, "hook").unwrap();
    assert!(
        snapshot_webhook_task(&target_dir, "hook")
            .unwrap()
            .unwrap()
            .task
            .enabled
    );

    retire_transferred_webhook_task(&source_dir, "hook", 100).unwrap();
    assert!(
        snapshot_webhook_task(&source_dir, "hook")
            .unwrap()
            .is_none()
    );
    assert!(
        snapshot_webhook_task(&target_dir, "hook")
            .unwrap()
            .is_some()
    );
}

#[test]
fn import_refuses_collision_and_gate_scripts_without_writing() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("target");
    let mut target = store(&dir);
    target.insert_task(&task("hook", 999)).unwrap();
    let snapshot = WebhookTaskSnapshot {
        task: task("hook", 100),
        admissions: vec![],
        deliveries: vec![],
        capture_armed_at_ms: None,
    };
    assert!(matches!(
        import_webhook_task(&dir, &snapshot),
        Err(ScheduleError::Conflict(_))
    ));
    assert_eq!(
        snapshot_webhook_task(&dir, "hook")
            .unwrap()
            .unwrap()
            .task
            .created_at_ms,
        999
    );

    let mut gated = task("gated", 100);
    gated.gate_script = Some("exit 0".into());
    let snapshot = WebhookTaskSnapshot {
        task: gated,
        admissions: vec![],
        deliveries: vec![],
        capture_armed_at_ms: None,
    };
    assert!(matches!(
        import_webhook_task(&dir, &snapshot),
        Err(ScheduleError::PermissionDenied(_))
    ));
    assert!(snapshot_webhook_task(&dir, "gated").unwrap().is_none());
}

#[test]
fn rollback_deletes_only_the_imported_generation() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("target");
    let _target = store(&dir);
    let snapshot = WebhookTaskSnapshot {
        task: task("hook", 100),
        admissions: vec![],
        deliveries: vec![],
        capture_armed_at_ms: None,
    };
    import_webhook_task(&dir, &snapshot).unwrap();
    rollback_imported_webhook_task(&dir, "hook", 999).unwrap();
    assert!(snapshot_webhook_task(&dir, "hook").unwrap().is_some());
    rollback_imported_webhook_task(&dir, "hook", 100).unwrap();
    rollback_imported_webhook_task(&dir, "hook", 100).unwrap();
    assert!(snapshot_webhook_task(&dir, "hook").unwrap().is_none());
}

/// W1-A state travels with the task: capture mode (in the schedule), the moment it was armed, and each delivery's
/// stored request (redacted query and headers, body, rendered prompt); rollback removes the arm row too.
#[test]
fn capture_mode_and_stored_requests_survive_the_transfer() {
    let temp = tempfile::tempdir().unwrap();
    let source_dir = temp.path().join("source");
    let target_dir = temp.path().join("target");
    let mut source = store(&source_dir);
    let mut armed = task("hook", 100);
    if let StoredSchedule::Webhook { capture_mode, .. } = &mut armed.schedule {
        *capture_mode = Some(true);
    }
    source.insert_task(&armed).unwrap();
    let armed_at = source.capture_armed_at("hook").unwrap();
    assert!(armed_at.is_some());
    let record = delivery("delivery-req", "hook");
    source.intake_webhook(&record).unwrap();
    let mut headers = std::collections::BTreeMap::new();
    headers.insert("content-type".to_owned(), "application/json".to_owned());
    let log = WebhookRequestLog {
        query: "a=1".into(),
        headers,
        body: r#"{"k":"v"}"#.into(),
        body_truncated: false,
        rendered_prompt: Some("Handle a delivery".into()),
    };
    source.record_webhook_request("delivery-req", &log).unwrap();
    source.finish_webhook("delivery-req", true, None).unwrap();

    let snapshot = snapshot_webhook_task(&source_dir, "hook").unwrap().unwrap();
    assert!(snapshot.task.schedule.capture_armed());
    assert_eq!(snapshot.capture_armed_at_ms, armed_at);
    assert_eq!(snapshot.deliveries[0].request.as_ref(), Some(&log));
    let decoded: WebhookTaskSnapshot =
        serde_json::from_str(&serde_json::to_string(&snapshot).unwrap()).unwrap();
    assert_eq!(decoded, snapshot);

    let target = store(&target_dir);
    import_webhook_task(&target_dir, &decoded).unwrap();
    import_webhook_task(&target_dir, &decoded).expect("identical import is idempotent");
    assert_eq!(target.capture_armed_at("hook").unwrap(), armed_at);
    let imported = snapshot_webhook_task(&target_dir, "hook").unwrap().unwrap();
    assert!(imported.task.schedule.capture_armed());
    assert_eq!(imported.deliveries[0].request.as_ref(), Some(&log));
    assert_eq!(
        target
            .get_delivery("hook", "delivery-req")
            .unwrap()
            .unwrap()
            .request,
        Some(log)
    );

    rollback_imported_webhook_task(&target_dir, "hook", 100).unwrap();
    assert_eq!(target.capture_armed_at("hook").unwrap(), None);
    assert!(
        snapshot_webhook_task(&target_dir, "hook")
            .unwrap()
            .is_none()
    );
}
