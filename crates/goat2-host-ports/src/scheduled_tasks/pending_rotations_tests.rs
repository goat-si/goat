//! Tests for the once-only webhook secret rotation journal (pending_rotations.rs, W2-B09).

use super::*;
use crate::scheduled_tasks::{
    CreateTaskRequest, StoredNotificationPolicy, StoredSchedule, StoredWebhookSignature,
};

fn service(dir: &Path) -> std::sync::Arc<ScheduledTaskService> {
    ScheduledTaskService::open(dir, None).expect("open scheduled tasks")
}

fn webhook_task(svc: &ScheduledTaskService) -> String {
    svc.create_task(CreateTaskRequest {
        project_id: "default".to_owned(),
        title: "Deploy hook".to_owned(),
        prompt: "Check the deploy".to_owned(),
        enabled: true,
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
            max_delivery_age_minutes: None,
            dedupe: None,
            filters: None,
            allow_checks_without_pull_request: None,
            capture_mode: None,
        },
        notification_policy: StoredNotificationPolicy::AllRuns,
        webhook_secret: Some("first-secret".to_owned()),
        ..Default::default()
    })
    .expect("create webhook task")
    .scheduled_task_id
}

fn interval_task(svc: &ScheduledTaskService) -> String {
    svc.create_task(CreateTaskRequest {
        project_id: "default".to_owned(),
        title: "Every minute".to_owned(),
        prompt: "Check".to_owned(),
        enabled: true,
        schedule: StoredSchedule::Interval { every_ms: 60_000 },
        notification_policy: StoredNotificationPolicy::AllRuns,
        ..Default::default()
    })
    .expect("create interval task")
    .scheduled_task_id
}

#[test]
fn rotation_returns_the_secret_once_and_stores_only_its_digest() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    let id = webhook_task(&svc);
    let before = svc.get_task(&id).unwrap().unwrap();

    let out = rotate_webhook_token(dir.path(), &svc, "req-1", &id).unwrap();
    let secret = out.webhook_secret_once.clone().expect("live secret");
    assert!(!out.secret_already_revealed);
    assert_eq!(out.task.webhook_signature.as_deref(), Some("set"));

    let after = svc.get_task(&id).unwrap().unwrap();
    assert_eq!(
        after.webhook_secret_digest,
        Some(digest_webhook_secret(&secret))
    );
    assert_ne!(after.webhook_secret_digest, before.webhook_secret_digest);
    // A signing-secret rotation leaves the URL token alone (rotate_webhook_token rotates it).
    assert_eq!(after.webhook_token, before.webhook_token);

    // The journal holds digests only, owner-only, never the plaintext.
    let path = journal_path(dir.path());
    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(
        !raw.contains(&secret),
        "journal must never hold the plaintext secret"
    );
    assert!(goat2_engine_api::private_fs::is_private(&path).unwrap());
    let entries = pending(dir.path()).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].old_secret_digest, before.webhook_secret_digest);

    finish(dir.path(), "req-1").unwrap();
    assert!(pending(dir.path()).unwrap().is_empty());
    assert!(!path.exists(), "an empty journal is removed");
}

/// Case B: the host stopped after the routine got the new secret but before the receipt was
/// recorded. The retry finishes without minting a second secret.
#[test]
fn retry_after_the_swap_never_mints_a_second_secret() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    let id = webhook_task(&svc);
    let first = rotate_webhook_token(dir.path(), &svc, "req-b", &id).unwrap();
    let digest = svc.get_task(&id).unwrap().unwrap().webhook_secret_digest;
    // No finish(): the receipt never landed.

    let svc = service(dir.path()); // a restart reopens the store
    let retry = rotate_webhook_token(dir.path(), &svc, "req-b", &id).unwrap();
    assert_eq!(retry.webhook_secret_once, None);
    assert!(retry.secret_already_revealed);
    assert_eq!(
        svc.get_task(&id).unwrap().unwrap().webhook_secret_digest,
        digest
    );
    assert_eq!(retry.task.scheduled_task_id, first.task.scheduled_task_id);
}

/// Case A: the host stopped after journalling but before the routine got the new secret. The
/// orphan entry is dropped and the retry rotates exactly once.
#[test]
fn retry_after_an_orphan_entry_rotates_once() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    let id = webhook_task(&svc);
    let old = svc.get_task(&id).unwrap().unwrap().webhook_secret_digest;
    save(
        &journal_path(dir.path()),
        &[PendingRotation {
            client_request_id: "req-a".to_owned(),
            task_id: id.clone(),
            new_secret_digest: digest_webhook_secret("never-stored"),
            old_secret_digest: old.clone(),
            created_at_ms: now_ms(),
            swapped: false,
        }],
    )
    .unwrap();
    assert_eq!(
        classify(&pending(dir.path()).unwrap()[0], &id, None),
        Recovery::Orphan
    );

    let out = rotate_webhook_token(dir.path(), &svc, "req-a", &id).unwrap();
    let secret = out.webhook_secret_once.expect("the retry rotates");
    let entries = pending(dir.path()).unwrap();
    assert_eq!(entries.len(), 1, "the orphan is replaced, not kept");
    assert_eq!(entries[0].new_secret_digest, digest_webhook_secret(&secret));
    assert_eq!(
        svc.get_task(&id).unwrap().unwrap().webhook_secret_digest,
        Some(digest_webhook_secret(&secret))
    );
}

#[test]
fn a_task_without_a_webhook_trigger_is_refused_and_nothing_is_journalled() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    let id = interval_task(&svc);
    let err = rotate_webhook_token(dir.path(), &svc, "req-i", &id).unwrap_err();
    assert!(matches!(
        err,
        RotateError::Schedule(ScheduleError::InvalidRequest(_))
    ));
    let err = rotate_webhook_token(dir.path(), &svc, "req-n", "sched_missing").unwrap_err();
    assert!(matches!(
        err,
        RotateError::Schedule(ScheduleError::NotFound(_))
    ));
    assert!(pending(dir.path()).unwrap().is_empty());
}

#[test]
fn an_unreadable_journal_fails_closed_without_rotating() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    let id = webhook_task(&svc);
    let before = svc.get_task(&id).unwrap().unwrap().webhook_secret_digest;
    let path = journal_path(dir.path());
    goat2_engine_api::private_fs::create_private_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"not json").unwrap();
    let err = rotate_webhook_token(dir.path(), &svc, "req-x", &id).unwrap_err();
    assert!(matches!(err, RotateError::Journal));
    assert_eq!(
        svc.get_task(&id).unwrap().unwrap().webhook_secret_digest,
        before
    );
}

#[test]
fn debug_output_never_shows_the_secret_or_digests() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    let id = webhook_task(&svc);
    let out = rotate_webhook_token(dir.path(), &svc, "req-d", &id).unwrap();
    let secret = out.webhook_secret_once.clone().unwrap();
    assert!(!format!("{out:?}").contains(&secret));
    let entry = &pending(dir.path()).unwrap()[0];
    assert!(!format!("{entry:?}").contains(&entry.new_secret_digest));
    let scrubbed = out.scrubbed();
    assert_eq!(scrubbed.webhook_secret_once, None);
    assert!(scrubbed.secret_already_revealed);
}

/// Review r1 P1-3: request A rotated and stopped before its receipt; request B then rotates the
/// same routine. A's retry must still answer without a secret and must not undo B's secret.
#[test]
fn a_later_rotation_keeps_an_earlier_unreceipted_swap_from_minting_again() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    let id = webhook_task(&svc);
    rotate_webhook_token(dir.path(), &svc, "req-a", &id).unwrap(); // A: swapped, no finish()
    let b = rotate_webhook_token(dir.path(), &svc, "req-b", &id).unwrap();
    let b_secret = b.webhook_secret_once.expect("B mints");
    let after_b = svc.get_task(&id).unwrap().unwrap().webhook_secret_digest;
    assert_eq!(after_b, Some(digest_webhook_secret(&b_secret)));
    let kept = pending(dir.path()).unwrap();
    assert!(
        kept.iter()
            .any(|e| e.client_request_id == "req-a" && e.swapped),
        "A's entry stays, marked swapped"
    );

    let retry_a = rotate_webhook_token(dir.path(), &svc, "req-a", &id).unwrap();
    assert_eq!(retry_a.webhook_secret_once, None);
    assert!(retry_a.secret_already_revealed);
    assert_eq!(
        svc.get_task(&id).unwrap().unwrap().webhook_secret_digest,
        after_b,
        "A's retry never replaces B's secret"
    );
}

/// Review r2 P1-3: a request id whose rotation of routine A swapped but never got its receipt is
/// refused on routine B (an idempotency conflict), and A's entry stays for A's own retry.
#[test]
fn a_reused_request_id_on_another_routine_is_refused_and_rotates_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    let a = webhook_task(&svc);
    let b = webhook_task(&svc);
    rotate_webhook_token(dir.path(), &svc, "req-x", &a).unwrap(); // swapped, no finish()
    let b_before = svc.get_task(&b).unwrap().unwrap().webhook_secret_digest;
    let err = rotate_webhook_token(dir.path(), &svc, "req-x", &b).unwrap_err();
    assert!(matches!(err, RotateError::ConflictingRequest));
    assert_eq!(
        svc.get_task(&b).unwrap().unwrap().webhook_secret_digest,
        b_before
    );
    let kept = pending(dir.path()).unwrap();
    assert!(
        kept.iter()
            .any(|e| e.client_request_id == "req-x" && e.task_id == a)
    );
    let retry_a = rotate_webhook_token(dir.path(), &svc, "req-x", &a).unwrap();
    assert_eq!(retry_a.webhook_secret_once, None);
    assert!(retry_a.secret_already_revealed);
}

/// Review r4 P1: ownership is checked before the routine is looked up, so a missing or non-webhook
/// target under another routine's pending request id is a conflict too.
#[test]
fn a_reused_request_id_conflicts_before_any_lookup() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    let a = webhook_task(&svc);
    let interval = interval_task(&svc);
    rotate_webhook_token(dir.path(), &svc, "req-y", &a).unwrap(); // swapped, no finish()
    for target in [interval.as_str(), "sched_missing"] {
        let err = rotate_webhook_token(dir.path(), &svc, "req-y", target).unwrap_err();
        assert!(
            matches!(err, RotateError::ConflictingRequest),
            "{target}: {err:?}"
        );
        let refused = rotate_command(dir.path(), &svc, "req-y", target).unwrap_err();
        assert_eq!(refused.reason, "idempotency_conflict", "{target}");
    }
    let blank = rotate_command(dir.path(), &svc, "req-y", " ").unwrap_err();
    assert_eq!(blank.reason, "idempotency_conflict");
}

/// Records what the ingress gateway was given: per sync, the task id, the routine's stored secret
/// digest at that moment, and the new secret. Refuses while `refuse` is set.
/// One sync: the task id, the stored digest at that moment and the new secret.
type SyncCall = (String, Option<String>, Option<String>);

#[derive(Default)]
struct RecordingGateway {
    calls: Mutex<Vec<SyncCall>>,
    refuse: std::sync::atomic::AtomicBool,
    /// Runs once inside the next sync, standing in for a write that lands meanwhile.
    during_sync: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl crate::scheduled_tasks::WebhookEndpointSync for RecordingGateway {
    fn sync(
        &self,
        task_id: &str,
        task: Option<&TaskRecord>,
        new_secret: Option<&str>,
    ) -> Result<(), String> {
        if let Some(write) = self.during_sync.lock().unwrap().take() {
            write();
        }
        if self.refuse.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("gateway unavailable".to_owned());
        }
        self.calls.lock().unwrap().push((
            task_id.to_owned(),
            task.and_then(|t| t.webhook_secret_digest.clone()),
            new_secret.map(str::to_owned),
        ));
        Ok(())
    }

    fn enqueue(
        &self,
        _delivery: &goat2_host_gateway::gateway::store::PendingWebhook,
    ) -> Result<(), String> {
        Ok(())
    }
}

fn with_gateway(svc: &ScheduledTaskService) -> std::sync::Arc<RecordingGateway> {
    let gateway = std::sync::Arc::new(RecordingGateway::default());
    svc.install_webhook_sync(gateway.clone());
    gateway
}

/// #6383 integration: the live gateway takes the new secret before the routine stores its digest,
/// so a rotation that reports success never leaves the gateway on the old secret.
#[test]
fn the_gateway_takes_the_new_secret_before_the_digest_is_stored() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    let id = webhook_task(&svc);
    let gateway = with_gateway(&svc);
    let old_digest = svc.get_task(&id).unwrap().unwrap().webhook_secret_digest;

    let out = rotate_webhook_token(dir.path(), &svc, "req-g", &id).unwrap();
    let secret = out.webhook_secret_once.expect("live secret");
    let calls = gateway.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1, "one gateway sync per rotation");
    let (task_id, digest_at_sync, sent) = &calls[0];
    assert_eq!(task_id, &id);
    assert_eq!(sent.as_deref(), Some(secret.as_str()));
    assert_eq!(
        digest_at_sync, &old_digest,
        "synced before the digest was stored"
    );
    assert_eq!(
        svc.get_task(&id).unwrap().unwrap().webhook_secret_digest,
        Some(digest_webhook_secret(&secret))
    );
}

/// A gateway that refuses the new secret leaves the routine as it was and keeps the journal entry
/// (an orphan: the routine never named the request as applied); the same request's retry replaces
/// it and rotates once when the gateway is back.
#[test]
fn a_gateway_refusal_rotates_nothing_and_the_retry_rotates_once() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    let id = webhook_task(&svc);
    let gateway = with_gateway(&svc);
    let before = svc.get_task(&id).unwrap().unwrap().webhook_secret_digest;

    gateway
        .refuse
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let err = rotate_webhook_token(dir.path(), &svc, "req-r", &id).unwrap_err();
    assert!(
        matches!(err, RotateError::Schedule(ScheduleError::Internal(_))),
        "{err:?}"
    );
    assert_eq!(
        svc.get_task(&id).unwrap().unwrap().webhook_secret_digest,
        before
    );
    let kept = pending(dir.path()).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].client_request_id, "req-r");

    gateway
        .refuse
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let out = rotate_webhook_token(dir.path(), &svc, "req-r", &id).unwrap();
    let secret = out.webhook_secret_once.expect("live secret on the retry");
    assert_eq!(
        svc.get_task(&id).unwrap().unwrap().webhook_secret_digest,
        Some(digest_webhook_secret(&secret))
    );
    assert_eq!(gateway.calls.lock().unwrap().len(), 1);
}

/// A routine authenticated by its URL token alone has no signing secret: refused, nothing
/// journalled, nothing sent to the gateway (URL token rotation is rotate_webhook_token's).
#[test]
fn a_url_token_routine_is_refused_without_journal_or_gateway_writes() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    let id = svc
        .create_task(CreateTaskRequest {
            project_id: "default".to_owned(),
            title: "Token hook".to_owned(),
            prompt: "Check".to_owned(),
            enabled: true,
            schedule: StoredSchedule::Webhook {
                signature: None,
                max_delivery_age_minutes: None,
                dedupe: None,
                filters: None,
                allow_checks_without_pull_request: None,
                capture_mode: None,
            },
            notification_policy: StoredNotificationPolicy::AllRuns,
            ..Default::default()
        })
        .unwrap()
        .scheduled_task_id;
    let gateway = with_gateway(&svc);
    let before = svc.get_task(&id).unwrap().unwrap();

    let err = rotate_webhook_token(dir.path(), &svc, "req-u", &id).unwrap_err();
    assert!(
        matches!(err, RotateError::Schedule(ScheduleError::InvalidRequest(_))),
        "{err:?}"
    );
    assert!(pending(dir.path()).unwrap().is_empty());
    assert!(gateway.calls.lock().unwrap().is_empty());
    let after = svc.get_task(&id).unwrap().unwrap();
    assert_eq!(after.webhook_token, before.webhook_token);
    assert_eq!(after.webhook_secret_digest, before.webhook_secret_digest);
}

/// A Standard Webhooks routine gets a `whsec_` base64 secret the gateway can decode.
#[test]
fn a_standard_webhooks_routine_gets_a_decodable_whsec_secret() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    let id = svc
        .create_task(CreateTaskRequest {
            project_id: "default".to_owned(),
            title: "Svix hook".to_owned(),
            prompt: "Check".to_owned(),
            enabled: true,
            schedule: StoredSchedule::Webhook {
                signature: Some(StoredWebhookSignature {
                    header: "webhook-signature".to_owned(),
                    prefix: None,
                    encoding: None,
                    required: Some(true),
                    secret_set: false,
                    secret_ref: None,
                    scheme: Some("standard_webhooks".to_owned()),
                }),
                max_delivery_age_minutes: None,
                dedupe: None,
                filters: None,
                allow_checks_without_pull_request: None,
                capture_mode: None,
            },
            notification_policy: StoredNotificationPolicy::AllRuns,
            webhook_secret: Some("whsec_c2VjcmV0LXNlY3JldC1zZWNyZXQ=".to_owned()),
            ..Default::default()
        })
        .unwrap()
        .scheduled_task_id;
    let out = rotate_webhook_token(dir.path(), &svc, "req-s", &id).unwrap();
    let secret = out.webhook_secret_once.expect("live secret");
    assert!(
        secret.starts_with("whsec_"),
        "standard webhooks secrets carry whsec_"
    );
    goat2_host_gateway::gateway::webhooks::decode_standard_webhooks_secret(&secret)
        .expect("the gateway decodes the minted secret");
}

/// Review r7 P1-1: request X rotated and stopped before its receipt; a desktop save then set a new
/// secret (#6383 update_task). X's retry finishes without minting and never overwrites that secret.
#[test]
fn a_desktop_secret_change_after_a_swap_never_makes_the_retry_mint_again() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    let id = webhook_task(&svc);
    let gateway = with_gateway(&svc);
    rotate_webhook_token(dir.path(), &svc, "req-x", &id).unwrap(); // swapped, no finish()
    svc.update_task(crate::scheduled_tasks::UpdateTaskRequest {
        id: id.clone(),
        webhook_secret: Some(Some("desktop-secret".to_owned())),
        ..Default::default()
    })
    .unwrap();
    let desktop = svc.get_task(&id).unwrap().unwrap().webhook_secret_digest;
    assert_eq!(desktop, Some(digest_webhook_secret("desktop-secret")));
    let syncs = gateway.calls.lock().unwrap().len();

    let retry = rotate_webhook_token(dir.path(), &svc, "req-x", &id).unwrap();
    assert_eq!(retry.webhook_secret_once, None);
    assert!(retry.secret_already_revealed);
    assert_eq!(
        svc.get_task(&id).unwrap().unwrap().webhook_secret_digest,
        desktop,
        "the retry never replaces the desktop's newer secret"
    );
    assert_eq!(
        gateway.calls.lock().unwrap().len(),
        syncs,
        "nothing reached the gateway"
    );
}

/// Review r7 P1-2: the store refuses the rotation after the gateway took the new secret. The digest
/// and the applied rotation roll back together, the journal entry stays, and the same request's
/// retry rotates once, putting the gateway on the secret it reveals.
#[test]
fn a_store_failure_after_the_gateway_keeps_the_journal_and_the_retry_rotates_once() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    let id = webhook_task(&svc);
    let gateway = with_gateway(&svc);
    let before = svc.get_task(&id).unwrap().unwrap().webhook_secret_digest;
    let db = rusqlite::Connection::open(
        dir.path()
            .join(crate::scheduled_tasks::SCHEDULED_TASKS_DB_FILE),
    )
    .unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_rotation BEFORE INSERT ON webhook_secret_rotations
         BEGIN SELECT RAISE(ABORT, 'injected store failure'); END;",
    )
    .unwrap();

    let err = rotate_webhook_token(dir.path(), &svc, "req-f", &id).unwrap_err();
    assert!(matches!(err, RotateError::Schedule(_)), "{err:?}");
    assert_eq!(
        gateway.calls.lock().unwrap().len(),
        1,
        "the gateway took the first secret"
    );
    assert_eq!(
        svc.get_task(&id).unwrap().unwrap().webhook_secret_digest,
        before,
        "the digest rolled back with the applied rotation"
    );
    let kept = pending(dir.path()).unwrap();
    assert!(
        kept.iter().any(|e| e.client_request_id == "req-f"),
        "the journal entry stays for the retry"
    );

    db.execute_batch("DROP TRIGGER fail_rotation;").unwrap();
    let out = rotate_webhook_token(dir.path(), &svc, "req-f", &id).unwrap();
    let secret = out.webhook_secret_once.expect("the retry rotates once");
    let calls = gateway.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[1].2.as_deref(),
        Some(secret.as_str()),
        "the gateway ends on the revealed secret"
    );
    assert_eq!(
        svc.get_task(&id).unwrap().unwrap().webhook_secret_digest,
        Some(digest_webhook_secret(&secret))
    );
    assert_eq!(pending(dir.path()).unwrap().len(), 1);
}

/// Review r8 P1: the scheduler writes routine rows under the store lock alone (capture, dispatch),
/// so one can land while a rotation waits on the gateway. The rotation patches the current row and
/// never writes back the snapshot it took before the sync.
#[test]
fn a_scheduler_write_during_the_gateway_sync_survives_the_rotation() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(dir.path());
    let id = webhook_task(&svc);
    let gateway = with_gateway(&svc);
    let db_path = dir
        .path()
        .join(crate::scheduled_tasks::SCHEDULED_TASKS_DB_FILE);
    let task_id = id.clone();
    *gateway.during_sync.lock().unwrap() = Some(Box::new(move || {
        let db = rusqlite::Connection::open(db_path).unwrap();
        db.execute(
            "UPDATE scheduled_tasks SET run_count = 7, last_run_status = 'running' WHERE id = ?1",
            rusqlite::params![task_id],
        )
        .unwrap();
    }));

    let out = rotate_webhook_token(dir.path(), &svc, "req-w", &id).unwrap();
    let secret = out.webhook_secret_once.expect("live secret");
    assert_eq!(out.task.run_count, 7, "the reply shows the current row");
    let stored = svc.get_task(&id).unwrap().unwrap();
    assert_eq!(stored.run_count, 7, "the scheduler's write is kept");
    assert_eq!(stored.last_run_status.as_str(), "running");
    assert_eq!(
        stored.webhook_secret_digest,
        Some(digest_webhook_secret(&secret))
    );
}
