use std::fs;
use std::path::PathBuf;

use tempfile::TempDir;

use super::*;
use crate::secrets::store::FileSecretStore;

struct Fixture {
    _dir: TempDir,
    db_path: PathBuf,
    secrets_dir: PathBuf,
    secrets: Arc<FileSecretStore>,
    store: OutboundWebhookStore,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("outbound.sqlite");
        let secrets_dir = dir.path().join("secrets");
        let secrets = Arc::new(FileSecretStore::open(&secrets_dir).unwrap());
        let store = OutboundWebhookStore::open(&db_path, secrets.clone()).unwrap();
        Self {
            _dir: dir,
            db_path,
            secrets_dir,
            secrets,
            store,
        }
    }

    fn reopen(self) -> Self {
        let Self {
            _dir,
            db_path,
            secrets_dir,
            secrets,
            store,
        } = self;
        drop(store);
        drop(secrets);
        let secrets = Arc::new(FileSecretStore::open(&secrets_dir).unwrap());
        let store = OutboundWebhookStore::open(&db_path, secrets.clone()).unwrap();
        Self {
            _dir,
            db_path,
            secrets_dir,
            secrets,
            store,
        }
    }
}

fn test_secret() -> WebhookSecret {
    WebhookSecret::new(b"0123456789abcdef0123456789abcdef".to_vec()).unwrap()
}

fn subscription(
    id: &str,
    created_at_ms: u64,
    events: Vec<OutboundEventKind>,
    enabled: bool,
) -> SubscriptionRecord {
    SubscriptionRecord {
        id: id.to_owned(),
        name: Some(format!("Subscription {id}")),
        url_display: "https://example.com".to_owned(),
        events,
        enabled,
        created_at_ms,
        updated_at_ms: created_at_ms,
    }
}

fn create_subscription(store: &OutboundWebhookStore, record: &SubscriptionRecord) {
    let url = format!(
        "https://example.com/hooks/{}?token={}",
        record.id, record.id
    );
    store
        .create_subscription(record, &url, &test_secret())
        .unwrap();
}

fn insert_bulk_deliveries(
    store: &OutboundWebhookStore,
    subscription_id: &str,
    count: i64,
    mixed_queue_states: bool,
) {
    let mut conn = store.conn.lock().unwrap_or_else(|p| p.into_inner());
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO outbound_webhook_deliveries (
                    id, subscription_id, event_id, event_kind, body, status, attempts,
                    next_attempt_at_ms, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, 'run.completed', X'7b7d', ?4, 0, ?5, ?5, ?5)",
            )
            .unwrap();
        for index in 0..count {
            let status = if mixed_queue_states && index % 2 == 0 {
                "in_flight"
            } else if mixed_queue_states {
                "pending"
            } else {
                "succeeded"
            };
            stmt.execute(params![
                format!("bulk-delivery-{index}"),
                subscription_id,
                format!("bulk-event-{index}"),
                status,
                index + 1,
            ])
            .unwrap();
        }
    }
    if !mixed_queue_states && count > 0 {
        tx.execute(
            "INSERT INTO outbound_webhook_attempts (
                delivery_id, attempt, started_at_ms, latency_ms, status_code, outcome, error
             ) VALUES ('bulk-delivery-0', 1, 1, 1, 204, 'succeeded', NULL)",
            [],
        )
        .unwrap();
    }
    tx.commit().unwrap();
}

fn finished_delivery_count(store: &OutboundWebhookStore) -> i64 {
    store
        .conn
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .query_row(
            "SELECT count(*) FROM outbound_webhook_deliveries
             WHERE status IN ('succeeded', 'failed')",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

fn assert_bytes_absent(bytes: &[u8], needle: &[u8], label: &str) {
    assert!(!needle.is_empty());
    assert!(
        !bytes.windows(needle.len()).any(|window| window == needle),
        "SQLite contains {label}"
    );
}

#[test]
fn subscription_round_trip_enable_delete_and_secret_removal() {
    let fixture = Fixture::new();
    let first = subscription("owh_first", 20, vec![OutboundEventKind::RunCompleted], true);
    let second = subscription("owh_second", 10, vec![OutboundEventKind::BoardAlert], true);
    create_subscription(&fixture.store, &first);
    create_subscription(&fixture.store, &second);

    assert_eq!(
        fixture
            .store
            .list_subscriptions()
            .unwrap()
            .into_iter()
            .map(|record| record.id)
            .collect::<Vec<_>>(),
        vec!["owh_second", "owh_first"]
    );
    assert_eq!(
        fixture.store.get_subscription(&first.id).unwrap(),
        Some(first.clone())
    );
    assert_eq!(fixture.store.get_subscription("missing").unwrap(), None);
    assert_eq!(fixture.store.count_enabled_subscriptions().unwrap(), 2);

    let secrets = fixture
        .store
        .subscription_secrets(&first.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        secrets.url,
        "https://example.com/hooks/owh_first?token=owh_first"
    );
    assert_eq!(secrets.secret.as_bytes(), test_secret().as_bytes());

    assert!(
        fixture
            .store
            .set_subscription_enabled(&first.id, false, 30)
            .unwrap()
    );
    assert!(
        !fixture
            .store
            .set_subscription_enabled("missing", false, 30)
            .unwrap()
    );
    let disabled = fixture.store.get_subscription(&first.id).unwrap().unwrap();
    assert!(!disabled.enabled);
    assert_eq!(disabled.updated_at_ms, 30);
    assert_eq!(fixture.store.count_enabled_subscriptions().unwrap(), 1);

    let secret_ref = fixture
        .store
        .conn
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .query_row(
            "SELECT secret_ref FROM outbound_webhook_subscriptions WHERE id = ?1",
            params![first.id],
            |row| row.get::<_, String>(0),
        )
        .unwrap();
    assert!(fixture.secrets.get(&secret_ref).unwrap().is_some());
    assert!(fixture.store.delete_subscription(&first.id).unwrap());
    assert!(!fixture.store.delete_subscription(&first.id).unwrap());
    assert!(fixture.secrets.get(&secret_ref).unwrap().is_none());
    assert_eq!(fixture.store.get_subscription(&first.id).unwrap(), None);
}

#[test]
fn failed_subscription_insert_rolls_back_secret_and_limit_is_enforced() {
    let fixture = Fixture::new();
    let record = subscription(
        "owh_duplicate",
        1,
        vec![OutboundEventKind::RunCompleted],
        true,
    );
    create_subscription(&fixture.store, &record);
    assert_eq!(fixture.secrets.names().unwrap().len(), 1);
    assert_eq!(
        fixture
            .store
            .create_subscription(&record, "https://example.com/other", &test_secret())
            .unwrap_err(),
        GatewayStoreError::Sqlite
    );
    assert_eq!(fixture.secrets.names().unwrap().len(), 1);

    for index in 1..MAX_SUBSCRIPTIONS {
        let record = subscription(
            &format!("owh_{index}"),
            u64::try_from(index + 1).unwrap(),
            vec![OutboundEventKind::RunFailed],
            true,
        );
        create_subscription(&fixture.store, &record);
    }
    let extra = subscription("owh_extra", 100, vec![OutboundEventKind::RunFailed], true);
    assert_eq!(
        fixture
            .store
            .create_subscription(&extra, "https://example.com/extra", &test_secret())
            .unwrap_err(),
        GatewayStoreError::CorruptData("outbound webhook subscription limit reached")
    );
    assert_eq!(fixture.secrets.names().unwrap().len(), 64);
}

#[test]
fn sqlite_never_contains_url_path_query_or_secret_material() {
    let fixture = Fixture::new();
    let record = subscription(
        "owh_private",
        1,
        vec![OutboundEventKind::RunCompleted],
        true,
    );
    let url = "https://example.com/private/callback/path?access_token=query-secret-value";
    let secret = WebhookSecret::new(b"unique-signing-secret-material-32b!".to_vec()).unwrap();
    fixture
        .store
        .create_subscription(&record, url, &secret)
        .unwrap();
    fixture
        .store
        .enqueue_event("evt-private", OutboundEventKind::RunCompleted, b"{}", 2)
        .unwrap();
    fixture
        .store
        .conn
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();

    let wal_path = {
        let mut path = fixture.db_path.as_os_str().to_os_string();
        path.push("-wal");
        PathBuf::from(path)
    };
    for bytes in [
        fs::read(&fixture.db_path).unwrap(),
        fs::read(&wal_path).unwrap(),
    ] {
        assert_bytes_absent(&bytes, secret.as_bytes(), "raw secret material");
        assert_bytes_absent(
            &bytes,
            BASE64_STANDARD.encode(secret.as_bytes()).as_bytes(),
            "encoded secret material",
        );
        assert_bytes_absent(&bytes, b"/private/callback/path", "URL path");
        assert_bytes_absent(&bytes, b"access_token=query-secret-value", "URL query");
        assert_bytes_absent(&bytes, url.as_bytes(), "full URL");
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            fs::metadata(&fixture.db_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn fan_out_filters_enabled_and_kind_and_deduplicates_event_ids() {
    let fixture = Fixture::new();
    for record in [
        subscription("owh_match", 1, vec![OutboundEventKind::RunCompleted], true),
        subscription(
            "owh_disabled",
            2,
            vec![OutboundEventKind::RunCompleted],
            false,
        ),
        subscription(
            "owh_other_kind",
            3,
            vec![OutboundEventKind::RunFailed],
            true,
        ),
    ] {
        create_subscription(&fixture.store, &record);
    }

    assert_eq!(
        fixture
            .store
            .enqueue_event(
                "evt-1",
                OutboundEventKind::RunCompleted,
                b"{\"ok\":true}",
                42
            )
            .unwrap(),
        1
    );
    assert_eq!(
        fixture
            .store
            .enqueue_event("evt-1", OutboundEventKind::RunCompleted, b"changed", 43)
            .unwrap(),
        0
    );
    let deliveries = fixture.store.deliveries_for("owh_match", 10).unwrap();
    assert_eq!(deliveries.len(), 1);
    let delivery = &deliveries[0];
    assert!(delivery.id.starts_with("odl_"));
    assert_eq!(delivery.event_id, "evt-1");
    assert_eq!(delivery.event_kind, OutboundEventKind::RunCompleted);
    assert_eq!(delivery.body, b"{\"ok\":true}");
    assert_eq!(delivery.status, DeliveryStatus::Pending);
    assert_eq!(delivery.attempts, 0);
    assert_eq!(delivery.next_attempt_at_ms, 42);
    assert!(
        fixture
            .store
            .deliveries_for("owh_disabled", 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        fixture
            .store
            .deliveries_for("owh_other_kind", 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(fixture.store.next_due_at().unwrap(), Some(42));
}

#[test]
fn queue_capacity_counts_pending_and_in_flight_rows() {
    let fixture = Fixture::new();
    let record = subscription(
        "owh_capacity",
        1,
        vec![OutboundEventKind::RunCompleted],
        true,
    );
    create_subscription(&fixture.store, &record);
    insert_bulk_deliveries(&fixture.store, &record.id, MAX_QUEUED_DELIVERIES, true);
    assert_eq!(
        fixture
            .store
            .enqueue_event(
                "evt-over-capacity",
                OutboundEventKind::RunCompleted,
                b"{}",
                2
            )
            .unwrap_err(),
        GatewayStoreError::CorruptData("outbound webhook queue capacity reached")
    );
}

#[test]
fn claim_due_is_ordered_limited_and_leaves_future_rows_untouched() {
    let fixture = Fixture::new();
    let record = subscription("owh_claim", 1, vec![OutboundEventKind::RunCompleted], true);
    create_subscription(&fixture.store, &record);
    for (event_id, due) in [("late", 30), ("early", 10), ("middle", 20), ("future", 100)] {
        fixture
            .store
            .enqueue_event(event_id, OutboundEventKind::RunCompleted, b"{}", due)
            .unwrap();
    }

    let claimed = fixture.store.claim_due(30, 2).unwrap();
    assert_eq!(
        claimed
            .iter()
            .map(|delivery| delivery.event_id.as_str())
            .collect::<Vec<_>>(),
        vec!["early", "middle"]
    );
    for delivery in claimed {
        assert_eq!(delivery.status, DeliveryStatus::InFlight);
        assert_eq!(delivery.updated_at_ms, 30);
        assert_eq!(
            fixture
                .store
                .get_delivery(&delivery.id)
                .unwrap()
                .unwrap()
                .status,
            DeliveryStatus::InFlight
        );
    }
    let late = fixture
        .store
        .deliveries_for(&record.id, 10)
        .unwrap()
        .into_iter()
        .find(|delivery| delivery.event_id == "late")
        .unwrap();
    assert_eq!(late.status, DeliveryStatus::Pending);
    assert_eq!(late.next_attempt_at_ms, 30);
    let future = fixture
        .store
        .deliveries_for(&record.id, 10)
        .unwrap()
        .into_iter()
        .find(|delivery| delivery.event_id == "future")
        .unwrap();
    assert_eq!(future.status, DeliveryStatus::Pending);
    assert_eq!(future.next_attempt_at_ms, 100);
    assert_eq!(future.updated_at_ms, 100);
    assert_eq!(fixture.store.next_due_at().unwrap(), Some(30));
    assert!(fixture.store.claim_due(29, 10).unwrap().is_empty());
}

#[test]
fn deliveries_are_newest_first_with_id_tiebreak_and_limit() {
    let fixture = Fixture::new();
    let record = subscription("owh_order", 1, vec![OutboundEventKind::RunCompleted], true);
    create_subscription(&fixture.store, &record);
    for (event_id, at) in [("old", 10), ("new-a", 20), ("new-b", 20)] {
        fixture
            .store
            .enqueue_event(event_id, OutboundEventKind::RunCompleted, b"{}", at)
            .unwrap();
    }
    let all = fixture.store.deliveries_for(&record.id, 10).unwrap();
    let mut expected = all.clone();
    expected.sort_by(|left, right| {
        right
            .created_at_ms
            .cmp(&left.created_at_ms)
            .then_with(|| right.id.cmp(&left.id))
    });
    assert_eq!(all, expected);
    assert_eq!(all.last().unwrap().event_id, "old");
    assert_eq!(
        fixture.store.deliveries_for(&record.id, 2).unwrap(),
        all[..2]
    );
}

#[test]
fn record_attempt_updates_retry_success_failure_and_attempt_log() {
    let fixture = Fixture::new();
    let record = subscription(
        "owh_attempts",
        1,
        vec![OutboundEventKind::RunCompleted],
        true,
    );
    create_subscription(&fixture.store, &record);
    for event_id in ["retry", "failure"] {
        fixture
            .store
            .enqueue_event(event_id, OutboundEventKind::RunCompleted, b"{}", 10)
            .unwrap();
    }
    let claimed = fixture.store.claim_due(10, 2).unwrap();
    let retry = claimed
        .iter()
        .find(|delivery| delivery.event_id == "retry")
        .unwrap();
    let failure = claimed
        .iter()
        .find(|delivery| delivery.event_id == "failure")
        .unwrap();
    let long_error = "é".repeat(MAX_ERROR_CHARS + 1);

    fixture
        .store
        .record_attempt(
            &AttemptRecord {
                delivery_id: retry.id.clone(),
                attempt: 1,
                started_at_ms: 20,
                latency_ms: 5,
                status_code: Some(503),
                outcome: AttemptOutcome::Retrying,
                error: Some(long_error),
            },
            NextStep::RetryAt(100),
        )
        .unwrap();
    let retried = fixture.store.get_delivery(&retry.id).unwrap().unwrap();
    assert_eq!(retried.status, DeliveryStatus::Pending);
    assert_eq!(retried.attempts, 1);
    assert_eq!(retried.next_attempt_at_ms, 100);
    assert_eq!(retried.updated_at_ms, 25);
    assert_eq!(retried.last_status_code, Some(503));
    assert_eq!(retried.last_latency_ms, Some(5));
    assert_eq!(
        retried.last_error.as_ref().unwrap().chars().count(),
        MAX_ERROR_CHARS
    );

    fixture
        .store
        .record_attempt(
            &AttemptRecord {
                delivery_id: retry.id.clone(),
                attempt: 2,
                started_at_ms: 100,
                latency_ms: 7,
                status_code: Some(204),
                outcome: AttemptOutcome::Succeeded,
                error: None,
            },
            NextStep::Succeeded,
        )
        .unwrap();
    let succeeded = fixture.store.get_delivery(&retry.id).unwrap().unwrap();
    assert_eq!(succeeded.status, DeliveryStatus::Succeeded);
    assert_eq!(succeeded.attempts, 2);
    assert_eq!(succeeded.next_attempt_at_ms, 100);
    assert_eq!(succeeded.updated_at_ms, 107);
    assert_eq!(succeeded.last_status_code, Some(204));
    assert_eq!(succeeded.last_error, None);
    assert_eq!(succeeded.last_latency_ms, Some(7));
    let attempts = fixture.store.attempts_for(&retry.id).unwrap();
    assert_eq!(attempts.len(), 2);
    assert_eq!(
        attempts
            .iter()
            .map(|attempt| attempt.attempt)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(attempts[0].outcome, AttemptOutcome::Retrying);
    assert_eq!(
        attempts[0].error.as_ref().unwrap().chars().count(),
        MAX_ERROR_CHARS
    );
    assert_eq!(attempts[1].outcome, AttemptOutcome::Succeeded);

    fixture
        .store
        .record_attempt(
            &AttemptRecord {
                delivery_id: failure.id.clone(),
                attempt: 1,
                started_at_ms: 30,
                latency_ms: 2,
                status_code: Some(400),
                outcome: AttemptOutcome::Failed,
                error: Some("http_400".to_owned()),
            },
            NextStep::Failed,
        )
        .unwrap();
    let failed = fixture.store.get_delivery(&failure.id).unwrap().unwrap();
    assert_eq!(failed.status, DeliveryStatus::Failed);
    assert_eq!(failed.attempts, 1);
    assert_eq!(failed.next_attempt_at_ms, 10);
    assert_eq!(failed.updated_at_ms, 32);
    assert_eq!(failed.last_status_code, Some(400));
    assert_eq!(failed.last_error.as_deref(), Some("http_400"));

    let missing = AttemptRecord {
        delivery_id: "missing".to_owned(),
        attempt: 1,
        started_at_ms: 1,
        latency_ms: 1,
        status_code: None,
        outcome: AttemptOutcome::Failed,
        error: Some("request_failed".to_owned()),
    };
    assert_eq!(
        fixture
            .store
            .record_attempt(&missing, NextStep::Failed)
            .unwrap_err(),
        GatewayStoreError::CorruptData("unknown delivery")
    );
}

#[test]
fn subscriptions_deliveries_attempts_and_recovery_survive_reopen() {
    let mut fixture = Fixture::new();
    let record = subscription("owh_reopen", 1, vec![OutboundEventKind::RunCompleted], true);
    create_subscription(&fixture.store, &record);
    fixture
        .store
        .enqueue_event(
            "evt-reopen",
            OutboundEventKind::RunCompleted,
            b"{\"persisted\":true}",
            10,
        )
        .unwrap();
    let claimed = fixture.store.claim_due(10, 1).unwrap().remove(0);

    fixture = fixture.reopen();
    assert_eq!(
        fixture.store.get_subscription(&record.id).unwrap(),
        Some(record.clone())
    );
    assert_eq!(
        fixture
            .store
            .subscription_secrets(&record.id)
            .unwrap()
            .unwrap()
            .secret
            .as_bytes(),
        test_secret().as_bytes()
    );
    assert_eq!(
        fixture
            .store
            .get_delivery(&claimed.id)
            .unwrap()
            .unwrap()
            .status,
        DeliveryStatus::InFlight
    );
    assert_eq!(fixture.store.recover_in_flight(50).unwrap(), 1);
    let recovered = fixture.store.get_delivery(&claimed.id).unwrap().unwrap();
    assert_eq!(recovered.status, DeliveryStatus::Pending);
    assert_eq!(recovered.next_attempt_at_ms, 50);
    assert_eq!(recovered.updated_at_ms, 50);
    assert_eq!(fixture.store.next_due_at().unwrap(), Some(50));

    fixture.store.claim_due(50, 1).unwrap();
    fixture
        .store
        .record_attempt(
            &AttemptRecord {
                delivery_id: claimed.id.clone(),
                attempt: 1,
                started_at_ms: 60,
                latency_ms: 3,
                status_code: Some(503),
                outcome: AttemptOutcome::Retrying,
                error: Some("http_503".to_owned()),
            },
            NextStep::RetryAt(80),
        )
        .unwrap();
    fixture = fixture.reopen();
    let persisted = fixture.store.get_delivery(&claimed.id).unwrap().unwrap();
    assert_eq!(persisted.status, DeliveryStatus::Pending);
    assert_eq!(persisted.body, b"{\"persisted\":true}");
    assert_eq!(persisted.attempts, 1);
    assert_eq!(persisted.next_attempt_at_ms, 80);
    assert_eq!(fixture.store.attempts_for(&claimed.id).unwrap().len(), 1);
    assert_eq!(fixture.store.next_due_at().unwrap(), Some(80));
}

#[test]
fn prune_deletes_finished_by_age_and_cascades_attempts() {
    let fixture = Fixture::new();
    let record = subscription(
        "owh_prune_age",
        1,
        vec![OutboundEventKind::RunCompleted],
        true,
    );
    create_subscription(&fixture.store, &record);
    for event_id in ["succeeded", "failed", "pending"] {
        fixture
            .store
            .enqueue_event(event_id, OutboundEventKind::RunCompleted, b"{}", 10)
            .unwrap();
    }
    let claimed = fixture.store.claim_due(10, 3).unwrap();
    for delivery in claimed
        .iter()
        .filter(|delivery| delivery.event_id != "pending")
    {
        let (next, outcome) = if delivery.event_id == "succeeded" {
            (NextStep::Succeeded, AttemptOutcome::Succeeded)
        } else {
            (NextStep::Failed, AttemptOutcome::Failed)
        };
        fixture
            .store
            .record_attempt(
                &AttemptRecord {
                    delivery_id: delivery.id.clone(),
                    attempt: 1,
                    started_at_ms: 20,
                    latency_ms: 0,
                    status_code: Some(204),
                    outcome,
                    error: None,
                },
                next,
            )
            .unwrap();
    }
    let finished_ids = claimed
        .iter()
        .filter(|delivery| delivery.event_id != "pending")
        .map(|delivery| delivery.id.clone())
        .collect::<Vec<_>>();
    assert_eq!(fixture.store.prune(1_000, 100).unwrap(), 2);
    for id in finished_ids {
        assert_eq!(fixture.store.get_delivery(&id).unwrap(), None);
        assert!(fixture.store.attempts_for(&id).unwrap().is_empty());
    }
    let remaining = fixture.store.deliveries_for(&record.id, 10).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].event_id, "pending");
    assert_eq!(
        fixture.store.prune(u64::MAX, 0).unwrap_err(),
        GatewayStoreError::CorruptData("timestamp overflow")
    );
}

#[test]
fn prune_enforces_finished_cap_and_removes_oldest_attempts() {
    let fixture = Fixture::new();
    let record = subscription(
        "owh_prune_cap",
        1,
        vec![OutboundEventKind::RunCompleted],
        true,
    );
    create_subscription(&fixture.store, &record);
    insert_bulk_deliveries(
        &fixture.store,
        &record.id,
        MAX_FINISHED_DELIVERIES + 1,
        false,
    );
    assert_eq!(
        finished_delivery_count(&fixture.store),
        MAX_FINISHED_DELIVERIES + 1
    );
    assert!(fixture.store.attempts_for("bulk-delivery-0").unwrap().len() == 1);

    assert_eq!(fixture.store.prune(0, 0).unwrap(), 1);
    assert_eq!(
        finished_delivery_count(&fixture.store),
        MAX_FINISHED_DELIVERIES
    );
    assert_eq!(fixture.store.get_delivery("bulk-delivery-0").unwrap(), None);
    assert!(
        fixture
            .store
            .attempts_for("bulk-delivery-0")
            .unwrap()
            .is_empty()
    );
    assert!(
        fixture
            .store
            .get_delivery("bulk-delivery-1")
            .unwrap()
            .is_some()
    );
}

#[test]
fn unknown_stored_event_kind_is_corrupt_data() {
    let fixture = Fixture::new();
    let record = subscription(
        "owh_corrupt",
        1,
        vec![OutboundEventKind::RunCompleted],
        true,
    );
    create_subscription(&fixture.store, &record);
    fixture
        .store
        .conn
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .execute(
            "UPDATE outbound_webhook_subscriptions SET events_json = '[\"future.event\"]' WHERE id = ?1",
            params![record.id],
        )
        .unwrap();
    assert_eq!(
        fixture.store.list_subscriptions().unwrap_err(),
        GatewayStoreError::CorruptData("unknown outbound webhook event")
    );
    assert_eq!(
        fixture
            .store
            .enqueue_event("evt", OutboundEventKind::RunCompleted, b"{}", 2)
            .unwrap_err(),
        GatewayStoreError::CorruptData("unknown outbound webhook event")
    );
}

#[test]
fn queue_capacity_counts_the_whole_fan_out() {
    let fixture = Fixture::new();
    for id in ["owh_cap_a", "owh_cap_b"] {
        create_subscription(
            &fixture.store,
            &subscription(id, 1, vec![OutboundEventKind::RunCompleted], true),
        );
    }
    // One slot left, two subscribers: the event is refused whole, never 10 001 rows.
    insert_bulk_deliveries(&fixture.store, "owh_cap_a", MAX_QUEUED_DELIVERIES - 1, true);
    assert_eq!(
        fixture
            .store
            .enqueue_event("evt-fan-out", OutboundEventKind::RunCompleted, b"{}", 2)
            .unwrap_err(),
        GatewayStoreError::CorruptData("outbound webhook queue capacity reached")
    );
    // An event nobody subscribes to is not refused.
    assert_eq!(
        fixture
            .store
            .enqueue_event("evt-board", OutboundEventKind::BoardAlert, b"{}", 2)
            .unwrap(),
        0
    );
}

#[test]
fn disabled_subscriptions_are_never_claimed_until_resumed() {
    let fixture = Fixture::new();
    let record = subscription("owh_pause", 1, vec![OutboundEventKind::RunCompleted], true);
    create_subscription(&fixture.store, &record);
    fixture
        .store
        .enqueue_event("evt-queued", OutboundEventKind::RunCompleted, b"{}", 10)
        .unwrap();
    assert!(
        fixture
            .store
            .set_subscription_enabled(&record.id, false, 11)
            .unwrap()
    );
    assert!(fixture.store.claim_due(1_000, 10).unwrap().is_empty());
    assert_eq!(fixture.store.next_due_at().unwrap(), None);
    assert!(
        fixture
            .store
            .set_subscription_enabled(&record.id, true, 12)
            .unwrap()
    );
    assert_eq!(fixture.store.next_due_at().unwrap(), Some(10));
    assert_eq!(fixture.store.claim_due(1_000, 10).unwrap().len(), 1);
}

#[test]
fn release_claim_returns_an_in_flight_delivery_without_counting_an_attempt() {
    let fixture = Fixture::new();
    let record = subscription(
        "owh_release",
        1,
        vec![OutboundEventKind::RunCompleted],
        true,
    );
    create_subscription(&fixture.store, &record);
    fixture
        .store
        .enqueue_event("evt-release", OutboundEventKind::RunCompleted, b"{}", 10)
        .unwrap();
    let claimed = fixture.store.claim_due(10, 1).unwrap();
    assert_eq!(claimed.len(), 1);
    assert!(fixture.store.release_claim(&claimed[0].id, 500).unwrap());
    let delivery = fixture.store.get_delivery(&claimed[0].id).unwrap().unwrap();
    assert_eq!(delivery.status, DeliveryStatus::Pending);
    assert_eq!(delivery.attempts, 0);
    assert_eq!(delivery.next_attempt_at_ms, 500);
    // Only an in-flight delivery is released.
    assert!(!fixture.store.release_claim(&claimed[0].id, 900).unwrap());
    assert!(!fixture.store.release_claim("odl_missing", 900).unwrap());
}

#[test]
fn a_payload_mode_commits_with_its_subscription_and_survives_reopen() {
    let fixture = Fixture::new();
    let record = subscription(
        "owh_generic",
        1,
        vec![OutboundEventKind::ThreadNeedsInput],
        false,
    );
    fixture
        .store
        .create_subscription_with_payload(
            &record,
            "https://example.com/hook",
            &test_secret(),
            PayloadMode::SafeGeneric,
        )
        .unwrap();
    // Re-enabled after a restart, it still gets the generic body only.
    let fixture = fixture.reopen();
    assert_eq!(
        fixture.store.payload_mode(&record.id).unwrap(),
        PayloadMode::SafeGeneric
    );
    assert!(
        fixture
            .store
            .set_subscription_enabled(&record.id, true, 2)
            .unwrap()
    );
    assert_eq!(
        fixture
            .store
            .enqueue_event_bodies(
                "evt",
                OutboundEventKind::ThreadNeedsInput,
                b"FULL",
                b"GEN",
                3
            )
            .unwrap(),
        1
    );
    let deliveries = fixture.store.deliveries_for(&record.id, 10).unwrap();
    assert_eq!(deliveries[0].body, b"GEN");
    // Deleting the subscription deletes its mode.
    assert!(fixture.store.delete_subscription(&record.id).unwrap());
    let conn = fixture.store.conn.lock().unwrap();
    let modes: i64 = conn
        .query_row(
            "SELECT count(*) FROM outbound_webhook_payload_modes",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(modes, 0);
}

#[test]
fn a_missing_or_unreadable_mode_never_widens_the_payload() {
    let fixture = Fixture::new();
    let missing = subscription(
        "owh_missing",
        1,
        vec![OutboundEventKind::ThreadCompleted],
        true,
    );
    create_subscription(&fixture.store, &missing);
    fixture
        .store
        .conn
        .lock()
        .unwrap()
        .execute("DELETE FROM outbound_webhook_payload_modes", [])
        .unwrap();
    assert_eq!(
        fixture.store.payload_mode(&missing.id).unwrap(),
        PayloadMode::SafeGeneric
    );
    fixture
        .store
        .enqueue_event_bodies(
            "evt-1",
            OutboundEventKind::ThreadCompleted,
            b"FULL",
            b"GEN",
            2,
        )
        .unwrap();
    assert_eq!(
        fixture.store.deliveries_for(&missing.id, 10).unwrap()[0].body,
        b"GEN"
    );

    let corrupt = subscription(
        "owh_corrupt",
        2,
        vec![OutboundEventKind::ThreadCompleted],
        true,
    );
    create_subscription(&fixture.store, &corrupt);
    fixture
        .store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE outbound_webhook_payload_modes SET mode = 'everything' WHERE subscription_id = ?1",
            params![corrupt.id],
        )
        .unwrap();
    assert_eq!(
        fixture
            .store
            .enqueue_event_bodies(
                "evt-2",
                OutboundEventKind::ThreadCompleted,
                b"FULL",
                b"GEN",
                3
            )
            .unwrap_err(),
        GatewayStoreError::CorruptData("invalid payload mode")
    );
    // The refused event queued nothing for anyone.
    assert_eq!(
        fixture.store.deliveries_for(&missing.id, 10).unwrap().len(),
        1
    );
    assert!(
        fixture
            .store
            .deliveries_for(&corrupt.id, 10)
            .unwrap()
            .is_empty()
    );
}
