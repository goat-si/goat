use goat2_contracts::{RequestId, RunId, ThreadId};
use goat2_thread_store::limit_auto_resume::{
    LimitAutoResumeError, LimitAutoResumeQueue, NewLimitAutoResumeHold,
};
use serde_json::json;
use tempfile::TempDir;

fn sample_hold(
    thread_id: &str,
    resets_at_unix_ms: i64,
    enqueued_at_unix_ms: i64,
) -> NewLimitAutoResumeHold {
    NewLimitAutoResumeHold {
        thread_id: ThreadId::from(thread_id),
        run_id: Some(RunId::from(format!("run-{thread_id}"))),
        request_id: Some(RequestId::new(format!("usage_limit:1:run-{thread_id}"))),
        provider_instance_id: "provider-a".to_owned(),
        resets_at_unix_ms,
        enqueued_at_unix_ms,
        reason: "Provider rate limit reached".to_owned(),
        payload_json: json!({"prompt": "continue"}).to_string(),
    }
}

#[test]
fn persists_across_restarts_and_dequeues_deterministically_by_resets_at() {
    let dir = TempDir::new().expect("tempdir");
    {
        let mut queue = LimitAutoResumeQueue::open_in_data_dir(dir.path()).expect("open");
        // Insert out of resets_at order, including exact timestamp ties.
        queue
            .enqueue(sample_hold("thr-late", 5_000, 100))
            .expect("enqueue late");
        queue
            .enqueue(sample_hold("thr-tie-b", 2_000, 101))
            .expect("enqueue tie-b");
        queue
            .enqueue(sample_hold("thr-early", 1_000, 102))
            .expect("enqueue early");
        queue
            .enqueue(sample_hold("thr-tie-a", 2_000, 103))
            .expect("enqueue tie-a");
        assert_eq!(queue.len().expect("len"), 4);
        assert_eq!(queue.next_due_unix_ms().expect("next due"), Some(1_000));
    }

    // Reopen from disk to prove restart durability.
    let mut reopened = LimitAutoResumeQueue::open_in_data_dir(dir.path()).expect("reopen");
    assert_eq!(reopened.len().expect("len after reopen"), 4);

    // Nothing due before 1_000.
    assert!(
        reopened
            .dequeue_due(999, 10)
            .expect("before due")
            .is_empty()
    );

    // At 2_000: thr-early (1000), then thr-tie-b (2000, seq earlier), then thr-tie-a (2000, seq later).
    let due = reopened.dequeue_due(2_000, 10).expect("dequeue due");
    let ids: Vec<&str> = due.iter().map(|h| h.thread_id.as_str()).collect();
    assert_eq!(ids, vec!["thr-early", "thr-tie-b", "thr-tie-a"]);

    // Only thr-late remains.
    assert_eq!(reopened.len().expect("remaining"), 1);
    assert_eq!(reopened.next_due_unix_ms().expect("next due"), Some(5_000));
}

#[test]
fn cancellation_when_user_stops_or_clears_thread_removes_even_leased_holds() {
    let dir = TempDir::new().expect("tempdir");
    let mut queue = LimitAutoResumeQueue::open_in_data_dir(dir.path()).expect("open");

    queue
        .enqueue(sample_hold("thr-stop", 1_000, 100))
        .expect("enqueue stop");
    queue
        .enqueue(sample_hold("thr-keep", 1_500, 100))
        .expect("enqueue keep");

    // Claim thr-stop with an active lease.
    let claimed = queue.claim_due(1_000, 10, 30_000).expect("claim");
    assert_eq!(claimed.len(), 1);
    let lease_token = claimed[0]
        .lease_token
        .clone()
        .expect("claimed hold carries lease token");

    // User stops/clears thr-stop while resume is in flight: cancel must succeed immediately.
    assert!(
        queue
            .cancel_thread(&ThreadId::from("thr-stop"))
            .expect("cancel")
    );
    assert!(
        !queue
            .cancel_thread(&ThreadId::from("thr-stop"))
            .expect("idempotent cancel")
    );

    // Late ack/nack with old lease token returns false (fenced out cleanly).
    assert!(
        !queue
            .ack_resumed(&ThreadId::from("thr-stop"), &lease_token)
            .expect("ack cancelled")
    );
    assert!(
        !queue
            .nack_retry(&ThreadId::from("thr-stop"), &lease_token, 2_000)
            .expect("nack cancelled")
    );

    // thr-keep is unaffected.
    assert_eq!(queue.len().expect("len"), 1);
    assert!(
        queue
            .get(&ThreadId::from("thr-keep"))
            .expect("get")
            .is_some()
    );
}

#[test]
fn lease_expiry_next_due_and_restart_reclaim_avoid_spin_and_stall() {
    let dir = TempDir::new().expect("tempdir");
    let lease_token;
    {
        let mut queue = LimitAutoResumeQueue::open_in_data_dir(dir.path()).expect("open");
        queue
            .enqueue(sample_hold("thr-1", 1_000, 100))
            .expect("enqueue");

        // Claim at t=1_000 with 5_000 ms TTL -> expires at t=6_000.
        let claimed = queue.claim_due(1_000, 10, 5_000).expect("claim");
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].attempt_count, 1);
        lease_token = claimed[0].lease_token.clone().expect("lease token");

        // While leased, next_due_unix_ms MUST advance to lease expiry (6_000), NOT spin at 1_000!
        assert_eq!(queue.next_due_unix_ms().expect("next due"), Some(6_000));
        assert!(
            queue
                .claim_due(5_999, 10, 5_000)
                .expect("still leased")
                .is_empty()
        );

        // At t=6_000 the expired lease is reclaimable!
        let reclaimed = queue.claim_due(6_000, 10, 5_000).expect("reclaim expired");
        assert_eq!(reclaimed.len(), 1);
        assert_eq!(reclaimed[0].attempt_count, 2);
        let new_token = reclaimed[0].lease_token.clone().expect("new lease token");
        assert_ne!(new_token, lease_token);

        // Stale lease token cannot ack or nack.
        assert!(
            !queue
                .ack_resumed(&ThreadId::from("thr-1"), &lease_token)
                .expect("stale ack")
        );
    }

    // Simulated host restart: release_all_leases makes in-flight holds immediately claimable.
    let mut restarted = LimitAutoResumeQueue::open_in_data_dir(dir.path()).expect("reopen");
    assert_eq!(restarted.release_all_leases().expect("release leases"), 1);
    assert_eq!(restarted.next_due_unix_ms().expect("next due"), Some(1_000));
    let claimed = restarted
        .claim_due(1_000, 10, 5_000)
        .expect("claim after restart");
    assert_eq!(claimed.len(), 1);
    let token = claimed[0].lease_token.clone().expect("token");
    assert!(
        restarted
            .ack_resumed(&ThreadId::from("thr-1"), &token)
            .expect("ack")
    );
    assert!(restarted.is_empty().expect("empty"));
}

#[test]
fn redacts_reason_and_enforces_bounds_and_integer_safety() {
    let dir = TempDir::new().expect("tempdir");
    let mut queue = LimitAutoResumeQueue::open_in_data_dir(dir.path()).expect("open");

    // Provider error text in reason is redacted before it is persisted to SQLite.
    let mut hold = sample_hold("thr-secret", 2_000, 100);
    hold.reason = "429 Bearer sk-secret-token-1234567890abcdef".to_owned();
    let stored = queue.enqueue(hold).expect("enqueue with redaction");
    assert!(!stored.reason.contains("sk-secret-token-1234567890abcdef"));
    let reopened = LimitAutoResumeQueue::open_in_data_dir(dir.path()).expect("reopen");
    let on_disk = reopened
        .get(&ThreadId::from("thr-secret"))
        .expect("get")
        .expect("hold present");
    assert!(!on_disk.reason.contains("sk-secret-token-1234567890abcdef"));
    drop(reopened);

    // Invalid timestamps / TTL / overflow rejected cleanly.
    let mut bad_time = sample_hold("thr-neg", -1, 100);
    assert!(matches!(
        queue.enqueue(bad_time.clone()),
        Err(LimitAutoResumeError::InvalidArgument(_))
    ));
    bad_time.resets_at_unix_ms = 100;
    bad_time.payload_json = "{not valid json".to_owned();
    assert!(matches!(
        queue.enqueue(bad_time),
        Err(LimitAutoResumeError::InvalidPayload(_))
    ));

    assert!(matches!(
        queue.claim_due(1_000, 10, 0),
        Err(LimitAutoResumeError::InvalidArgument(_))
    ));
    assert!(matches!(
        queue.claim_due(i64::MAX - 5, 10, 100),
        Err(LimitAutoResumeError::IntegerRange)
    ));
    assert!(queue.dequeue_due(10_000, 0).expect("limit 0").is_empty());

    // Debug output redacts payload_json.
    let stored_dbg = format!("{stored:?}");
    assert!(!stored_dbg.contains("hello"), "{stored_dbg}");
    assert!(stored_dbg.contains("<redacted>"), "{stored_dbg}");
}

#[test]
fn upsert_bumps_tie_order_nack_respects_resets_at_cancel_run_and_schema_version_check() {
    let dir = TempDir::new().expect("tempdir");
    {
        let mut queue = LimitAutoResumeQueue::open_in_data_dir(dir.path()).expect("open");
        queue
            .enqueue(sample_hold("thr-a", 2_000, 100))
            .expect("enqueue a");
        queue
            .enqueue(sample_hold("thr-b", 2_000, 101))
            .expect("enqueue b");

        // Re-enqueuing thr-a bumps its seq so thr-b dequeues before thr-a on the 2_000 tie.
        queue
            .enqueue(sample_hold("thr-a", 2_000, 102))
            .expect("re-enqueue a");

        // peek_due does not mutate state or attempt_count; usize::MAX limit is safely capped.
        let peeked = queue.peek_due(2_000, usize::MAX).expect("peek");
        let peek_ids: Vec<&str> = peeked.iter().map(|h| h.thread_id.as_str()).collect();
        assert_eq!(peek_ids, vec!["thr-b", "thr-a"]);
        assert_eq!(peeked[0].attempt_count, 0);

        // cancel_run ignores mismatched run_id and removes matching run_id.
        assert!(
            !queue
                .cancel_run(&ThreadId::from("thr-b"), &RunId::from("run-wrong"))
                .expect("wrong run")
        );
        assert!(
            queue
                .cancel_run(&ThreadId::from("thr-b"), &RunId::from("run-thr-b"))
                .expect("matching run")
        );

        // Claim thr-a and nack with an earlier retry_at (1_500 < resets_at 2_000): clamps to 2_000.
        let claimed = queue.claim_due(2_000, 10, 5_000).expect("claim a");
        let token = claimed[0].lease_token.clone().expect("token");
        assert!(
            queue
                .nack_retry(&ThreadId::from("thr-a"), &token, 1_500)
                .expect("nack")
        );
        let refreshed = queue
            .get(&ThreadId::from("thr-a"))
            .expect("get a")
            .expect("present");
        assert_eq!(refreshed.next_attempt_at_unix_ms, 2_000);
        assert_eq!(refreshed.lease_token, None);

        // Re-claim and nack with a later backoff (3_500 > 2_000): advances next_due_unix_ms.
        let claimed2 = queue.claim_due(2_000, 10, 5_000).expect("claim a2");
        let token2 = claimed2[0].lease_token.clone().expect("token2");
        assert!(
            queue
                .nack_retry(&ThreadId::from("thr-a"), &token2, 3_500)
                .expect("nack backoff")
        );
        assert_eq!(queue.next_due_unix_ms().expect("next due"), Some(3_500));
    }

    // Future schema version fails closed cleanly without destroying data.
    let db_path = dir.path().join(goat2_thread_store::LIMIT_AUTO_RESUME_FILE);
    {
        let conn = rusqlite::Connection::open(&db_path).expect("raw sqlite open");
        conn.pragma_update(None, "user_version", 99)
            .expect("bump version");
    }
    let err = LimitAutoResumeQueue::open(&db_path).expect_err("future schema must fail");
    assert!(matches!(err, LimitAutoResumeError::SchemaVersion(99)));
}

#[test]
fn hold_payload_round_trips_byte_for_byte() {
    let dir = TempDir::new().expect("tempdir");
    let mut queue = LimitAutoResumeQueue::open_in_data_dir(dir.path()).expect("open");
    let payload = r#"{"max_tokens":4096,"session_id":"s-1","providerSessionId":"p-9","prompt":"keep my session_token note"}"#;
    let mut hold = sample_hold("thr-payload", 2_000, 100);
    hold.payload_json = payload.to_owned();
    let stored = queue.enqueue(hold).expect("enqueue");
    assert_eq!(stored.payload_json, payload);
    drop(queue);

    let reopened = LimitAutoResumeQueue::open_in_data_dir(dir.path()).expect("reopen");
    let loaded = reopened
        .get(&ThreadId::from("thr-payload"))
        .expect("get")
        .expect("hold present");
    assert_eq!(loaded.payload_json, payload);
}
