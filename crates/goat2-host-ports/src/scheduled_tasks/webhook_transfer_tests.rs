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
        creator_project_id: None,
        gate_script: None,
        gate_timeout_ms: None,
        timing: StoredTiming::default(),
        created_at_ms,
        updated_at_ms: 2_000,
        starts_at_ms: None,
        expires_at_ms: None,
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

    lock_webhook_task_for_export(&source_dir, "hook", "transfer-1").unwrap();
    let snapshot = snapshot_webhook_task(&source_dir, "hook").unwrap().unwrap();
    assert_eq!(snapshot.deliveries, vec![record]);
    assert_eq!(snapshot.admissions.len(), 1);
    let json = serde_json::to_string(&snapshot).unwrap();
    assert!(json.contains("external/reference"));
    let decoded: WebhookTaskSnapshot = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, snapshot);

    let _target = store(&target_dir);
    import_webhook_task(&target_dir, &decoded, "transfer-1").unwrap();
    import_webhook_task(&target_dir, &decoded, "transfer-1")
        .expect("identical import is idempotent");
    let imported = snapshot_webhook_task(&target_dir, "hook").unwrap().unwrap();
    assert!(!imported.task.enabled);
    assert_eq!(imported.task.next_run_at_ms, None);
    assert_eq!(imported.admissions, snapshot.admissions);
    assert_eq!(imported.deliveries, snapshot.deliveries);
    activate_imported_webhook_task(&target_dir, "hook", "transfer-1").unwrap();
    activate_imported_webhook_task(&target_dir, "hook", "transfer-1").unwrap();
    assert!(release_webhook_task_lock(&target_dir, "hook", "transfer-1").unwrap());
    assert!(
        snapshot_webhook_task(&target_dir, "hook")
            .unwrap()
            .unwrap()
            .task
            .enabled
    );

    retire_transferred_webhook_task(&source_dir, "hook", 100, "transfer-1").unwrap();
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
        routing: None,
        applied_secret_rotation: None,
    };
    assert!(matches!(
        import_webhook_task(&dir, &snapshot, "transfer-1"),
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
        routing: None,
        applied_secret_rotation: None,
    };
    assert!(matches!(
        import_webhook_task(&dir, &snapshot, "transfer-1"),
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
        routing: None,
        applied_secret_rotation: None,
    };
    import_webhook_task(&dir, &snapshot, "transfer-1").unwrap();
    rollback_imported_webhook_task(&dir, "hook", 999, "transfer-1").unwrap();
    assert!(snapshot_webhook_task(&dir, "hook").unwrap().is_some());
    rollback_imported_webhook_task(&dir, "hook", 100, "transfer-1").unwrap();
    rollback_imported_webhook_task(&dir, "hook", 100, "transfer-1").unwrap();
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
    import_webhook_task(&target_dir, &decoded, "transfer-1").unwrap();
    import_webhook_task(&target_dir, &decoded, "transfer-1")
        .expect("identical import is idempotent");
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

    rollback_imported_webhook_task(&target_dir, "hook", 100, "transfer-1").unwrap();
    assert_eq!(target.capture_armed_at("hook").unwrap(), None);
    assert!(
        snapshot_webhook_task(&target_dir, "hook")
            .unwrap()
            .is_none()
    );
}

/// While a transfer holds a webhook task, every owner write is refused before it commits (update, token rotation,
/// delete, delete by thread, as a whole) and other tasks are untouched; the lock goes with activation, rollback,
/// retirement or release.
#[test]
fn a_transfer_lock_refuses_owner_writes_until_it_is_released() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("source");
    let mut tasks = store(&dir);
    let mut other = task("other", 100);
    other.webhook_token = Some("other-token".into());
    tasks.insert_task(&task("hook", 100)).unwrap();
    tasks.insert_task(&other).unwrap();
    lock_webhook_task_for_export(&dir, "hook", "transfer-1").unwrap();
    lock_webhook_task_for_export(&dir, "hook", "transfer-1")
        .expect("idempotent for the same transfer");
    assert!(matches!(
        lock_webhook_task_for_export(&dir, "hook", "transfer-2"),
        Err(ScheduleError::Conflict(_))
    ));
    assert!(matches!(
        lock_webhook_task_for_export(&dir, "missing", "transfer-1"),
        Err(ScheduleError::NotFound(_))
    ));

    let mut renamed = task("hook", 100);
    renamed.title = "Renamed".into();
    assert!(matches!(
        tasks.update_task(&renamed),
        Err(ScheduleError::Conflict(_))
    ));
    assert!(matches!(
        tasks.set_webhook_token("hook", "rotated", 5),
        Err(ScheduleError::Conflict(_))
    ));
    assert!(matches!(
        tasks.delete_task("hook"),
        Err(ScheduleError::Conflict(_))
    ));
    assert!(matches!(
        tasks.delete_tasks_by_bound_thread("thr_source"),
        Err(ScheduleError::Conflict(_))
    ));
    assert!(
        tasks.get_task("other").unwrap().is_some(),
        "a refused bulk delete deletes nothing"
    );
    other.title = "Still editable".into();
    tasks.update_task(&other).unwrap();
    assert!(matches!(
        tasks.update_task(&task("missing", 1)),
        Err(ScheduleError::NotFound(_))
    ));
    assert!(!tasks.delete_task("missing").unwrap());
    assert_eq!(
        tasks.get_task("hook").unwrap().unwrap().title,
        "Portable hook"
    );

    assert!(release_webhook_task_lock(&dir, "hook", "transfer-1").unwrap());
    assert_eq!(webhook_task_transfer_lock(&dir, "hook").unwrap(), None);
    tasks.update_task(&renamed).unwrap();
    assert!(tasks.set_webhook_token("hook", "rotated", 5).unwrap());

    lock_webhook_task_for_export(&dir, "hook", "transfer-3").unwrap();
    retire_transferred_webhook_task(&dir, "hook", 100, "transfer-3").unwrap();
    assert_eq!(webhook_task_transfer_lock(&dir, "hook").unwrap(), None);
}

/// The target's import is held by its transfer (no owner enable before activation or before promotion); the
/// transfer hands it over last, and a replay after the owner changed it leaves it as the owner set it.
#[test]
fn an_import_is_held_until_activation_hands_it_to_the_owner() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("target");
    let mut tasks = store(&dir);
    let snapshot = WebhookTaskSnapshot {
        task: task("hook", 100),
        admissions: vec![],
        deliveries: vec![],
        capture_armed_at_ms: None,
        routing: None,
        applied_secret_rotation: None,
    };
    import_webhook_task(&dir, &snapshot, "transfer-1").unwrap();
    assert_eq!(
        webhook_task_transfer_lock(&dir, "hook").unwrap(),
        Some(("transfer-1".to_owned(), "target".to_owned()))
    );
    let mut enabled = tasks.get_task("hook").unwrap().unwrap();
    enabled.enabled = true;
    assert!(matches!(
        tasks.update_task(&enabled),
        Err(ScheduleError::Conflict(_))
    ));
    assert!(matches!(
        activate_imported_webhook_task(&dir, "hook", "transfer-2"),
        Err(ScheduleError::Conflict(_))
    ));
    activate_imported_webhook_task(&dir, "hook", "transfer-1").unwrap();
    assert!(tasks.get_task("hook").unwrap().unwrap().enabled);
    assert!(matches!(
        tasks.update_task(&tasks.get_task("hook").unwrap().unwrap()),
        Err(ScheduleError::Conflict(_))
    ));
    assert!(release_webhook_task_lock(&dir, "hook", "transfer-1").unwrap());
    assert_eq!(webhook_task_transfer_lock(&dir, "hook").unwrap(), None);
    let mut paused = tasks.get_task("hook").unwrap().unwrap();
    assert!(paused.enabled);
    paused.enabled = false;
    tasks.update_task(&paused).unwrap();
    activate_imported_webhook_task(&dir, "hook", "transfer-1").unwrap();
    assert!(!tasks.get_task("hook").unwrap().unwrap().enabled);
}

/// Round 2, finding 5: a stale rollback replay of an earlier transfer never deletes a newer import of the same task
/// generation (portable imports keep the creation time); rollback acts only under its own transfer lock.
#[test]
fn a_stale_rollback_never_deletes_a_newer_import() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("target");
    let _target = store(&dir);
    let snapshot = WebhookTaskSnapshot {
        task: task("hook", 100),
        admissions: vec![],
        deliveries: vec![delivery("delivery-1", "hook")],
        capture_armed_at_ms: None,
        routing: None,
        applied_secret_rotation: None,
    };
    import_webhook_task(&dir, &snapshot, "transfer-1").unwrap();
    rollback_imported_webhook_task(&dir, "hook", 100, "transfer-1").unwrap();
    import_webhook_task(&dir, &snapshot, "transfer-2").unwrap();
    rollback_imported_webhook_task(&dir, "hook", 100, "transfer-1").unwrap();
    let kept = snapshot_webhook_task(&dir, "hook").unwrap();
    assert!(kept.is_some(), "a stale rollback deleted the newer import");
    assert_eq!(kept.unwrap().deliveries.len(), 1);
    assert_eq!(
        webhook_task_transfer_lock(&dir, "hook").unwrap(),
        Some(("transfer-2".to_owned(), "target".to_owned()))
    );
    rollback_imported_webhook_task(&dir, "hook", 100, "transfer-2").unwrap();
    assert!(snapshot_webhook_task(&dir, "hook").unwrap().is_none());
    assert_eq!(webhook_task_transfer_lock(&dir, "hook").unwrap(), None);
}

fn post_with_semantic_filter() -> StoredWebhookRouting {
    StoredWebhookRouting {
        semantic_filter: Some(crate::scheduled_tasks::StoredSemanticFilter {
            instruction: "a failed deploy of the api service".into(),
            min_confidence: 0.8,
        }),
        delivery_mode: crate::scheduled_tasks::StoredWebhookDeliveryMode::Post,
    }
}

/// #6402 verifier (B-06 x B-02): the routing (semantic filter, delivery mode) lives in its own column beside the
/// task row and travels in the snapshot, so a post-only, filtered routine never becomes a plain "run" on the target.
#[test]
fn webhook_routing_survives_the_transfer() {
    let temp = tempfile::tempdir().unwrap();
    let source_dir = temp.path().join("source");
    let target_dir = temp.path().join("target");
    let mut source = store(&source_dir);
    source.insert_task(&task("hook", 100)).unwrap();
    let routing = post_with_semantic_filter();
    source.set_webhook_routing("hook", Some(&routing)).unwrap();
    let snapshot = snapshot_webhook_task(&source_dir, "hook").unwrap().unwrap();
    let decoded: WebhookTaskSnapshot =
        serde_json::from_str(&serde_json::to_string(&snapshot).unwrap()).unwrap();
    let target = store(&target_dir);
    import_webhook_task(&target_dir, &decoded, "transfer-1").unwrap();
    assert_eq!(
        target.webhook_routing("hook").unwrap(),
        Some(routing.clone())
    );
    import_webhook_task(&target_dir, &decoded, "transfer-1")
        .expect("identical import is idempotent");
    assert_eq!(target.webhook_routing("hook").unwrap(), Some(routing));
}

/// A retry whose routing differs from the earlier attempt's import is refused like any other changed field.
#[test]
fn a_retry_with_other_webhook_routing_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let source_dir = temp.path().join("source");
    let target_dir = temp.path().join("target");
    let mut source = store(&source_dir);
    source.insert_task(&task("hook", 100)).unwrap();
    source
        .set_webhook_routing("hook", Some(&post_with_semantic_filter()))
        .unwrap();
    let snapshot = snapshot_webhook_task(&source_dir, "hook").unwrap().unwrap();
    let mut target = store(&target_dir);
    import_webhook_task(&target_dir, &snapshot, "transfer-1").unwrap();
    let mut other = post_with_semantic_filter();
    other.delivery_mode = crate::scheduled_tasks::StoredWebhookDeliveryMode::Run;
    target.set_webhook_routing("hook", Some(&other)).unwrap();
    assert!(matches!(
        import_webhook_task(&target_dir, &snapshot, "transfer-1"),
        Err(ScheduleError::Conflict(_))
    ));
    assert_eq!(target.webhook_routing("hook").unwrap(), Some(other));
}

/// Unreadable routing on the source fails the snapshot closed instead of travelling as "no routing".
#[test]
fn an_unreadable_webhook_routing_fails_the_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("source");
    let mut source = store(&dir);
    source.insert_task(&task("hook", 100)).unwrap();
    drop(source);
    rusqlite::Connection::open(dir.join(crate::scheduled_tasks::SCHEDULED_TASKS_DB_FILE))
        .unwrap()
        .execute(
            "UPDATE scheduled_tasks SET webhook_routing_json = '{\"deliveryMode\":\"broadcast\"}' WHERE id = 'hook'",
            [],
        )
        .unwrap();
    assert!(snapshot_webhook_task(&dir, "hook").is_err());
}

/// An invalid routing in a snapshot (blank instruction, confidence out of range, "post" without a bound thread, or
/// the default spelled out) fails validation, so an import never stores it.
#[test]
fn an_invalid_webhook_routing_is_never_imported() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("target");
    let _target = store(&dir);
    let mut unbound = task("hook", 100);
    unbound.bound_thread_id = None;
    let blank = StoredWebhookRouting {
        semantic_filter: Some(crate::scheduled_tasks::StoredSemanticFilter {
            instruction: "  ".into(),
            min_confidence: 0.8,
        }),
        ..Default::default()
    };
    let mut out_of_range = post_with_semantic_filter();
    out_of_range
        .semantic_filter
        .as_mut()
        .unwrap()
        .min_confidence = 1.5;
    for (task, routing) in [
        (task("hook", 100), blank),
        (task("hook", 100), out_of_range),
        (unbound, post_with_semantic_filter()),
        (task("hook", 100), StoredWebhookRouting::default()),
    ] {
        let snapshot = WebhookTaskSnapshot {
            task,
            admissions: vec![],
            deliveries: vec![],
            capture_armed_at_ms: None,
            routing: Some(routing),
            applied_secret_rotation: None,
        };
        assert!(snapshot.validate().is_err());
        assert!(import_webhook_task(&dir, &snapshot, "transfer-1").is_err());
        assert!(snapshot_webhook_task(&dir, "hook").unwrap().is_none());
    }
}

/// W2-B09 x B-02: the signing-secret rotation last applied to the routine (once-only rotation) travels with it, so
/// a retry of that rotation request on the target is answered as already applied instead of rotating again.
#[test]
fn the_applied_secret_rotation_survives_the_transfer() {
    let temp = tempfile::tempdir().unwrap();
    let source_dir = temp.path().join("source");
    let target_dir = temp.path().join("target");
    let mut source = store(&source_dir);
    source.insert_task(&task("hook", 100)).unwrap();
    source
        .apply_webhook_secret_rotation("hook", "rotated-digest", 200, "request-1")
        .unwrap();
    let snapshot = snapshot_webhook_task(&source_dir, "hook").unwrap().unwrap();
    let decoded: WebhookTaskSnapshot =
        serde_json::from_str(&serde_json::to_string(&snapshot).unwrap()).unwrap();
    let target = store(&target_dir);
    import_webhook_task(&target_dir, &decoded, "transfer-1").unwrap();
    assert_eq!(
        target
            .applied_webhook_secret_rotation("hook")
            .unwrap()
            .as_deref(),
        Some("request-1")
    );
    import_webhook_task(&target_dir, &decoded, "transfer-1")
        .expect("identical import is idempotent");
}
