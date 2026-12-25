use super::*;

fn sample_item(cause_key: &str) -> ProactiveBriefingItem {
    ProactiveBriefingItem {
        cause_key: cause_key.into(),
        source_kind: ProactiveSourceKind::Github,
        urgency: ProactiveUrgencyTier::Nudge,
        title: "CI failed on PR #42".into(),
        summary: "Check linux-fast failed".into(),
        source_label: "goat-si/goat #42".into(),
        mute_source_id: "goat-si/goat".into(),
        updated_at_ms: 1_000,
        thread_id: None,
        external_url: Some("https://github.com/goat-si/goat/pull/42".into()),
        repo: Some("goat-si/goat".into()),
        project_id: None,
        draft_id: None,
        why_surfaced: "CI failure on open PR".into(),
        watch: None,
    }
}

#[test]
fn dedup_snooze_and_deferred_state_machine() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = ProactiveStore::open(dir.path()).expect("open");

    let item = sample_item("pr_ci:goat-si/goat#42:sha1");
    assert!(
        store
            .record_candidate(&item, "goat-si/goat#42", "sha1", DedupStatus::Active, 1000)
            .expect("record")
    );
    // Same cause_key is ignored on duplicate arrival.
    assert!(
        !store
            .record_candidate(&item, "goat-si/goat#42", "sha1", DedupStatus::Active, 2000)
            .expect("dup")
    );

    // Snooze until 5000.
    assert!(store.snooze_cause(&item.cause_key, 5000).expect("snooze"));
    assert!(
        store
            .list_pending_candidates(true, 10)
            .expect("list")
            .is_empty()
    );

    // Not yet expired at 4999.
    assert_eq!(store.wake_expired_snoozes(4999).expect("wake"), 0);
    assert!(
        store
            .list_pending_candidates(true, 10)
            .expect("list")
            .is_empty()
    );

    // Expired at 5000: wakes once back to active.
    assert_eq!(store.wake_expired_snoozes(5000).expect("wake"), 1);
    let pending = store.list_pending_candidates(true, 10).expect("list");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].status, DedupStatus::Active);
}

#[test]
fn draft_one_shot_approval_nonce_and_payload_binding() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = ProactiveStore::open(dir.path()).expect("open");
    let briefing = ProactiveBriefing {
        id: "brf_1".into(),
        bot_id: "goat".into(),
        kind: ProactiveBriefingKind::MorningBriefing,
        trigger_kind: ProactiveTriggerKind::Manual,
        firing_id: "manual:1".into(),
        created_at_ms: 1000,
        title: "Morning Briefing".into(),
        summary: "1 item".into(),
        items: vec![sample_item("slack:C1:1700.1")],
        provenance: ProactiveProvenance {
            trigger_kind: ProactiveTriggerKind::Manual,
            firing_id: "manual:1".into(),
            evaluated_at_ms: 1000,
            timezone: "UTC".into(),
            sources_scanned: vec!["slack".into()],
            incomplete_sources: Vec::new(),
            token_cost_est: 0,
            late_catch_up: false,
        },
        status: ProactiveBriefingStatus::Unread,
        token_cost_est: 0,
    };
    let draft = ProactiveDraft {
        id: "drf_1".into(),
        briefing_id: "brf_1".into(),
        platform: ProactiveDraftPlatform::Discord,
        connection_id: "discord-passive".into(),
        channel_id: "123456789".into(),
        channel_name: "#ops".into(),
        thread_ts: None,
        reply_to_message_id: Some("999".into()),
        author_label: "alice".into(),
        source_excerpt: "Can you check deploy?".into(),
        draft_text: "Looking into it now.".into(),
        status: ProactiveDraftStatus::Pending,
        external_message_id: None,
        error_message: None,
        created_at_ms: 1000,
        spent_at_ms: None,
    };
    assert!(
        store
            .insert_briefing_atomic(&briefing, &[draft], 1000)
            .expect("insert")
    );
    // Duplicate firing_id is rejected idempotently.
    assert!(
        !store
            .insert_briefing_atomic(&briefing, &[], 1000)
            .expect("dup firing")
    );

    let challenge = store.prepare_draft_send("drf_1", 2000).expect("prepare");
    let text = "Edited reply: checking now.";
    let digest = sha256_hex(text.as_bytes());

    // Wrong payload digest fails closed.
    assert!(
        store
            .claim_draft_for_send(
                "drf_1",
                &challenge.approval_nonce,
                "123456789",
                None,
                text,
                "0000",
                "proactive-draft:drf_1",
                2500
            )
            .is_err()
    );
    // Wrong channel fails closed.
    assert!(
        store
            .claim_draft_for_send(
                "drf_1",
                &challenge.approval_nonce,
                "999999999",
                None,
                text,
                &digest,
                "proactive-draft:drf_1",
                2500
            )
            .is_err()
    );
    // Expired nonce fails closed.
    assert!(
        store
            .claim_draft_for_send(
                "drf_1",
                &challenge.approval_nonce,
                "123456789",
                None,
                text,
                &digest,
                "proactive-draft:drf_1",
                challenge.expires_at_ms + 1
            )
            .is_err()
    );
    // Exact match succeeds once.
    let claimed = store
        .claim_draft_for_send(
            "drf_1",
            &challenge.approval_nonce,
            "123456789",
            None,
            text,
            &digest,
            "proactive-draft:drf_1",
            2500,
        )
        .expect("claim");
    assert_eq!(claimed.draft.status, ProactiveDraftStatus::Sending);

    // Second attempt fails with draft_already_spent.
    let second = store.claim_draft_for_send(
        "drf_1",
        &challenge.approval_nonce,
        "123456789",
        None,
        text,
        &digest,
        "proactive-draft:drf_1",
        2600,
    );
    assert!(second.unwrap_err().contains("draft_already_spent"));

    // Startup crash recovery marks in-flight Discord draft as ambiguous (never retries).
    store.recover_inflight_drafts_on_startup().expect("recover");
    let after = store
        .get_draft_record("drf_1")
        .expect("get")
        .expect("exists");
    assert_eq!(after.draft.status, ProactiveDraftStatus::Ambiguous);
}

fn proactive_pragma(conn: &Connection, name: &str) -> i64 {
    conn.pragma_query_value(None, name, |row| row.get(0))
        .unwrap()
}

#[test]
fn a_new_proactive_store_is_incremental_with_a_bounded_wal() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = ProactiveStore::open(dir.path()).expect("open");
    let conn = store.connect().expect("connect");
    // auto_vacuum must be asked for before WAL writes the first page, or SQLite ignores it.
    assert_eq!(proactive_pragma(&conn, "auto_vacuum"), 2);
    assert_eq!(
        proactive_pragma(&conn, "journal_size_limit"),
        64 * 1024 * 1024
    );
}

#[test]
fn a_legacy_proactive_store_is_converted_by_upkeep_and_keeps_its_rows() {
    let dir = tempfile::tempdir().expect("tempdir");
    {
        let store = ProactiveStore::open(dir.path()).expect("open");
        store
            .record_audit(
                "bot",
                ProactiveBriefingKind::MorningBriefing,
                ProactiveTriggerKind::Schedule,
                ProactiveAuditOutcome::Surfaced,
                7,
                &[],
                "kept",
                1_000,
            )
            .expect("audit");
        let conn = store.connect().expect("connect");
        conn.execute_batch(
            "PRAGMA auto_vacuum = NONE; VACUUM;
             CREATE TABLE junk (b BLOB);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 200)
             INSERT INTO junk SELECT zeroblob(3500) FROM n;
             DROP TABLE junk;",
        )
        .unwrap();
        assert_eq!(proactive_pragma(&conn, "auto_vacuum"), 0);
    }
    let store = ProactiveStore::open(dir.path()).expect("reopen");
    {
        let conn = store.connect().expect("connect");
        assert_eq!(
            proactive_pragma(&conn, "auto_vacuum"),
            0,
            "open never runs the VACUUM"
        );
    }
    store.maintain_storage().expect("upkeep");
    let conn = store.connect().expect("connect");
    assert_eq!(proactive_pragma(&conn, "auto_vacuum"), 2);
    assert_eq!(proactive_pragma(&conn, "freelist_count"), 0);
    drop(conn);
    let audit = store.list_audit(10).expect("list");
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].detail, "kept");
}

/// Hundreds of reads and writes share one connection, and a firing already looked up costs no query.
#[test]
fn proactive_store_reuses_one_connection_and_caches_firings() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = ProactiveStore::open(dir.path()).expect("open");
    for n in 0..200 {
        assert!(
            !store
                .has_firing_id("morning:goat:2026-12-22")
                .expect("read")
        );
        store
            .record_completed_firing(&format!("sweep:{n}"), ProactiveAuditOutcome::NothingToDo, n)
            .expect("write");
    }
    store
        .record_completed_firing(
            "morning:goat:2026-12-22",
            ProactiveAuditOutcome::Surfaced,
            1,
        )
        .expect("write");
    assert!(
        store
            .has_firing_id("morning:goat:2026-12-22")
            .expect("read")
    );
    assert!(
        store
            .has_firing_id("sweep:0")
            .expect("evicted from the cache, read from disk")
    );
    assert_eq!(store.connections_opened(), 1);
}

/// Channel changes and runs each keep their own newest 200 rows.
#[test]
fn audit_rows_of_runs_and_of_channel_changes_are_pruned_apart() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = ProactiveStore::open(dir.path()).expect("open");
    let count = |channels: bool| -> (i64, String) {
        store
            .connect()
            .unwrap()
            .query_row(
                "SELECT COUNT(*), MIN(printf('%05d', created_at_ms)) FROM proactive_audit_log
                 WHERE (sources_json = ?1) = ?2",
                params![CHANNEL_CHANGE, channels],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    };
    for n in 0..210 {
        store
            .record_channel_changes("goat", &["Muted".into()], n)
            .unwrap();
    }
    assert_eq!(count(true), (200, "00010".into()));
    for n in 1_000..1_230 {
        store
            .record_audit(
                "goat",
                ProactiveBriefingKind::ContextualNudge,
                ProactiveTriggerKind::Schedule,
                ProactiveAuditOutcome::NothingToDo,
                0,
                &[],
                "check",
                n,
            )
            .unwrap();
    }
    assert_eq!(count(false), (200, "01030".into()));
    assert_eq!(count(true), (200, "00010".into()));
}

#[test]
fn a_shared_folder_gets_a_rollback_journal() {
    let dir = tempfile::tempdir().unwrap();
    goat2_host_kit::sqlite_journal::testing::opens_in_rollback(dir.path(), FILE, |dir| {
        ProactiveStore::open(dir).unwrap();
    });
}
