use super::*;
use serde_json::json;

fn kv_result(
    store: &CellJournalStore,
    thread: &str,
    lineage: &str,
    step: u32,
    path: &str,
    args: Value,
) -> Value {
    match store
        .kv_execute_step(thread, lineage, step, path, &args)
        .unwrap()
    {
        ReplayDecision::ReplayHit { result, .. } => result,
        other => panic!("unexpected KV decision: {other:?}"),
    }
}

#[test]
fn kv_replay_null_missing_and_thread_isolation() {
    let store = CellJournalStore::new();
    let key = json!({"key":"k"});
    assert_eq!(
        kv_result(&store, "a", "one", 0, "goat.load", key.clone()),
        json!({"found":false})
    );
    kv_result(
        &store,
        "a",
        "one",
        1,
        "goat.store",
        json!({"key":"k","value":null}),
    );
    assert_eq!(
        kv_result(&store, "a", "one", 2, "goat.load", key.clone()),
        json!({"found":true,"value":null})
    );
    assert_eq!(
        kv_result(&store, "b", "one", 0, "goat.load", key.clone()),
        json!({"found":false})
    );
    assert_eq!(
        kv_result(&store, "a", "one", 3, "goat.delete", key.clone()),
        json!({"deleted":true})
    );
    assert_eq!(
        kv_result(&store, "a", "one", 2, "goat.load", key.clone()),
        json!({"found":true,"value":null})
    );
    assert_eq!(
        kv_result(&store, "a", "one", 3, "goat.delete", key.clone()),
        json!({"deleted":true})
    );
    assert_eq!(
        kv_result(&store, "a", "two", 0, "goat.load", key),
        json!({"found":false})
    );
    assert!(matches!(
        store
            .kv_execute_step("a", "one", 1, "goat.store", &json!({"key":"k","value":1}))
            .unwrap(),
        ReplayDecision::IdempotencyConflict { .. }
    ));
}

#[test]
fn kv_atomic_failure_rolls_back_mutation_and_step() {
    let store = CellJournalStore::new();
    store.conn.lock().unwrap().execute_batch("CREATE TRIGGER fail_step BEFORE INSERT ON code_cell_steps BEGIN SELECT RAISE(ABORT, 'injected'); END;").unwrap();
    assert!(
        store
            .kv_execute_step("t", "l", 0, "goat.store", &json!({"key":"k","value":1}))
            .is_err()
    );
    let conn = store.conn.lock().unwrap();
    let kv: i64 = conn
        .query_row("SELECT COUNT(*) FROM code_cell_kv", [], |r| r.get(0))
        .unwrap();
    let steps: i64 = conn
        .query_row("SELECT COUNT(*) FROM code_cell_steps", [], |r| r.get(0))
        .unwrap();
    assert_eq!((kv, steps), (0, 0));
}

#[test]
fn kv_fence_preserves_on_rollback_and_purges_pinned_replay() {
    let store = CellJournalStore::new();
    kv_result(
        &store,
        "t",
        "l",
        0,
        "goat.store",
        json!({"key":"k","value":1}),
    );
    store.pin_for_request("t", "l", "request", None);
    store.fence_thread("t").unwrap();
    assert_eq!(
        store
            .kv_execute_step("t", "l", 1, "goat.delete", &json!({"key":"k"}))
            .unwrap_err()
            .reason,
        "thread_deleted"
    );
    store.unfence_thread("t").unwrap();
    assert_eq!(
        kv_result(&store, "t", "other", 0, "goat.load", json!({"key":"k"})),
        json!({"found":true,"value":1})
    );
    store.fence_thread("t").unwrap();
    store.purge_fenced_thread("t").unwrap();
    let conn = store.conn.lock().unwrap();
    for table in [
        "code_cell_kv",
        "code_cell_steps",
        "code_cell_pins",
        "code_cell_journals",
    ] {
        let count: i64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE thread_id='t'"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
}

#[test]
fn kv_limits_and_expiry() {
    let store = CellJournalStore::new();
    assert_eq!(
        store
            .kv_execute_step("t", "l", 0, "goat.store", &json!({"key":"", "value":0}))
            .unwrap_err()
            .reason,
        "invalid_kv_key"
    );
    assert_eq!(
        store
            .kv_execute_step(
                "t",
                "l",
                0,
                "goat.store",
                &json!({"key":"k", "value":"x".repeat(KV_MAX_VALUE_BYTES)})
            )
            .unwrap_err()
            .reason,
        "kv_value_too_large"
    );
    for i in 0..KV_MAX_ENTRIES_PER_THREAD {
        kv_result(
            &store,
            "t",
            "l",
            i as u32,
            "goat.store",
            json!({"key":format!("k{i}"),"value":i}),
        );
    }
    assert_eq!(
        store
            .kv_execute_step(
                "t",
                "l",
                64,
                "goat.store",
                &json!({"key":"overflow","value":0})
            )
            .unwrap_err()
            .reason,
        "kv_entry_limit"
    );
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE code_cell_kv SET expires_at_ms=0 WHERE thread_id='t'",
            [],
        )
        .unwrap();
    assert_eq!(
        kv_result(&store, "t", "l", 64, "goat.load", json!({"key":"k0"})),
        json!({"found":false})
    );
    let payload = "x".repeat(KV_MAX_VALUE_BYTES - 2);
    for i in 0..7 {
        kv_result(
            &store,
            "bytes",
            "l",
            i,
            "goat.store",
            json!({"key":format!("k{i}"),"value":payload}),
        );
    }
    assert_eq!(
        store
            .kv_execute_step(
                "bytes",
                "l",
                7,
                "goat.store",
                &json!({"key":"overflow","value":payload})
            )
            .unwrap_err()
            .reason,
        "kv_bytes_limit"
    );
}

#[test]
fn kv_restart_replays_committed_result_and_retry_purge() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journal.sqlite");
    {
        let store = CellJournalStore::open(&path).unwrap();
        kv_result(
            &store,
            "t",
            "l",
            0,
            "goat.store",
            json!({"key":"k","value":7}),
        );
        store.fence_thread("t").unwrap();
        store.conn.lock().unwrap().execute_batch("CREATE TRIGGER fail_purge BEFORE DELETE ON code_cell_kv BEGIN SELECT RAISE(ABORT, 'injected'); END;").unwrap();
        assert!(store.purge_fenced_thread("t").is_err());
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER fail_purge")
            .unwrap();
    }
    let store = CellJournalStore::open(&path).unwrap();
    assert_eq!(store.fenced_threads().unwrap(), vec!["t"]);
    store.unfence_thread("t").unwrap();
    assert_eq!(
        kv_result(
            &store,
            "t",
            "l",
            0,
            "goat.store",
            json!({"key":"k","value":7})
        ),
        json!({"stored":true})
    );
    store.fence_thread("t").unwrap();
    store.purge_fenced_thread("t").unwrap();
    store.unfence_thread("t").unwrap();
    assert_eq!(
        kv_result(&store, "t", "fresh", 0, "goat.load", json!({"key":"k"})),
        json!({"found":false})
    );
}

#[test]
fn kv_store_racing_delete_cannot_survive_purge() {
    use std::sync::{Arc, Barrier};
    let store = Arc::new(CellJournalStore::new());
    let barrier = Arc::new(Barrier::new(2));
    let writer_store = store.clone();
    let writer_barrier = barrier.clone();
    let writer = std::thread::spawn(move || {
        writer_barrier.wait();
        writer_store.kv_execute_step("t", "l", 0, "goat.store", &json!({"key":"k","value":42}))
    });
    barrier.wait();
    store.begin_thread_delete("t").unwrap();
    store.purge_fenced_thread("t").unwrap();
    let outcome = writer.join().unwrap();
    if let Err(error) = outcome {
        assert_eq!(error.reason, "thread_deleted");
    }
    store.unfence_thread("t").unwrap();
    assert_eq!(
        kv_result(&store, "t", "new", 0, "goat.load", json!({"key":"k"})),
        json!({"found":false})
    );
}

#[test]
fn startup_reconcile_preserves_live_and_purges_deleted() {
    let store = CellJournalStore::new();
    for thread in ["live", "deleted"] {
        kv_result(
            &store,
            thread,
            "l",
            0,
            "goat.store",
            json!({"key":"k","value":1}),
        );
        store.begin_thread_delete(thread).unwrap();
    }
    store.reconcile_fences(|thread| thread == "live").unwrap();
    assert_eq!(
        kv_result(&store, "live", "new", 0, "goat.load", json!({"key":"k"})),
        json!({"found":true,"value":1})
    );
    assert_eq!(store.fenced_threads().unwrap(), vec!["deleted"]);
    store.unfence_thread("deleted").unwrap();
    assert_eq!(
        kv_result(&store, "deleted", "new", 0, "goat.load", json!({"key":"k"})),
        json!({"found":false})
    );
}

#[test]
fn failed_purge_keeps_fence_until_retry_before_restore() {
    let store = CellJournalStore::new();
    kv_result(
        &store,
        "t",
        "l",
        0,
        "goat.store",
        json!({"key":"k","value":1}),
    );
    store.begin_thread_delete("t").unwrap();
    store.conn.lock().unwrap().execute_batch("CREATE TRIGGER fail_delete BEFORE DELETE ON code_cell_kv BEGIN SELECT RAISE(ABORT, 'injected'); END;").unwrap();
    assert!(store.purge_fenced_thread("t").is_err());
    assert_eq!(
        store
            .kv_execute_step("t", "l", 1, "goat.load", &json!({"key":"k"}))
            .unwrap_err()
            .reason,
        "thread_deleted"
    );
    store
        .conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER fail_delete")
        .unwrap();
    store.purge_fenced_thread("t").unwrap();
    store.unfence_thread("t").unwrap();
    assert_eq!(
        kv_result(&store, "t", "restored", 0, "goat.load", json!({"key":"k"})),
        json!({"found":false})
    );
}

#[test]
fn kv_oldest_thread_is_evicted_at_global_limit() {
    let store = CellJournalStore::new();
    for i in 0..256 {
        let thread = format!("t{i:03}");
        kv_result(
            &store,
            &thread,
            "l",
            0,
            "goat.store",
            json!({"key":"k","value":i}),
        );
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE code_cell_kv SET updated_at_ms=?2 WHERE thread_id=?1",
                params![thread, i],
            )
            .unwrap();
    }
    kv_result(
        &store,
        "new",
        "l",
        0,
        "goat.store",
        json!({"key":"k","value":0}),
    );
    assert_eq!(
        kv_result(&store, "t000", "fresh", 0, "goat.load", json!({"key":"k"})),
        json!({"found":false})
    );
    assert_eq!(
        kv_result(&store, "t001", "fresh", 0, "goat.load", json!({"key":"k"})),
        json!({"found":true,"value":1})
    );
}

#[test]
fn canonical_json_sorts_keys_recursively_and_matches_fingerprint() {
    let a = json!({"b": 1, "a": {"z": true, "y": [1, {"d": 2, "c": 3}]}});
    let b = json!({"a": {"y": [1, {"c": 3, "d": 2}], "z": true}, "b": 1});
    assert_eq!(canonical_json(&a), canonical_json(&b));
    assert_eq!(
        step_fingerprint("provider.update", &a),
        step_fingerprint("provider.update", &b)
    );
    assert_ne!(
        step_fingerprint("provider.update", &a),
        step_fingerprint("provider.remove", &a)
    );
}

#[test]
fn replay_hit_and_idempotency_conflict_detection() {
    let store = CellJournalStore::new();
    let args = json!({"b": 2, "a": 1});
    let decision = store.replay_or_admit("t1", "lin1", 0, "thread.list", &args);
    let ReplayDecision::Execute { key, fingerprint } = decision else {
        panic!("expected Execute, got {decision:?}");
    };
    assert_eq!(key, "codecell:lin1:step:0");
    store
        .record_completed(
            "t1",
            "lin1",
            0,
            "thread.list",
            fingerprint,
            key.clone(),
            json!({"threads": ["a"]}),
        )
        .unwrap();

    // Equivalent JSON with reordered keys hits deterministic replay.
    let hit = store.replay_or_admit("t1", "lin1", 0, "thread.list", &json!({"a": 1, "b": 2}));
    assert_eq!(
        hit,
        ReplayDecision::ReplayHit {
            result: json!({"threads": ["a"]}),
            key: "codecell:lin1:step:0".to_owned(),
        }
    );

    // Mutated arguments at the same step MUST return IdempotencyConflict, never stale data.
    let arg_conflict =
        store.replay_or_admit("t1", "lin1", 0, "thread.list", &json!({"a": 1, "b": 999}));
    assert_eq!(
        arg_conflict,
        ReplayDecision::IdempotencyConflict {
            step_index: 0,
            expected_path: "thread.list".to_owned(),
            actual_path: "thread.list".to_owned(),
        }
    );

    // Different path at the same step MUST return IdempotencyConflict.
    let path_conflict = store.replay_or_admit("t1", "lin1", 0, "project.list", &args);
    assert_eq!(
        path_conflict,
        ReplayDecision::IdempotencyConflict {
            step_index: 0,
            expected_path: "thread.list".to_owned(),
            actual_path: "project.list".to_owned(),
        }
    );
}

#[test]
fn durable_sqlite_journal_persists_completed_unknown_and_pins_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("code_cell_journals.sqlite");

    {
        let store = CellJournalStore::open(&db_path).unwrap();
        assert!(!store.has_lineage("t1", "lin_persist"));
        store.create_lineage("t1", "lin_persist");
        assert!(store.has_lineage("t1", "lin_persist"));
        let args0 = json!({"limit": 5});
        store
            .record_completed(
                "t1",
                "lin_persist",
                0,
                "thread.list",
                step_fingerprint("thread.list", &args0),
                step_key("lin_persist", 0),
                json!({"threads": ["a"]}),
            )
            .unwrap();
        let args1 = json!({"instanceId": "codex", "codeMode": "off"});
        store
            .record_unknown_outcome(
                "t1",
                "lin_persist",
                1,
                "provider.update",
                step_fingerprint("provider.update", &args1),
                step_key("lin_persist", 1),
            )
            .unwrap();
        store.pin_for_request("t1", "lin_persist", "req_persist", None);
    }

    // Reopen from disk: completed step replays, unknown_outcome step fails closed!
    let reopened = CellJournalStore::open(&db_path).unwrap();
    assert!(reopened.has_lineage("t1", "lin_persist"));
    assert!(!reopened.has_lineage("t1", "lin_never_created"));
    assert_eq!(
        reopened.replay_or_admit("t1", "lin_persist", 0, "thread.list", &json!({"limit": 5})),
        ReplayDecision::ReplayHit {
            result: json!({"threads": ["a"]}),
            key: "codecell:lin_persist:step:0".to_owned(),
        }
    );
    assert_eq!(
        reopened.replay_or_admit(
            "t1",
            "lin_persist",
            1,
            "provider.update",
            &json!({"instanceId": "codex", "codeMode": "off"}),
        ),
        ReplayDecision::UnknownOutcome {
            step_index: 1,
            path: "provider.update".to_owned(),
        }
    );
    let steps = reopened.completed_steps_meta("t1", "lin_persist");
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0].status, "ok");
    assert_eq!(steps[1].status, "unknown_outcome");
}

#[test]
fn abort_summary_redacts_first_then_truncates_utf8_korean_and_emoji_safely() {
    let store = CellJournalStore::new();
    for step in 0..5u32 {
        let args = json!({"i": step});
        let fp = step_fingerprint("thread.read", &args);
        let k = step_key("lin_utf8", step);
        store
            .record_completed(
                "t1",
                "lin_utf8",
                step,
                "thread.read",
                fp,
                k,
                json!({"ok": true}),
            )
            .unwrap();
    }
    // Build an args string with a secret right near the 512-byte boundary plus Korean & emoji.
    let prefix = "한글테스트🚀".repeat(40);
    let raw_args = format!("{prefix} SECRET_TOKEN_12345 끝🚀한글");
    let summary = store.abort_summary(
        "t1",
        "lin_utf8",
        5,
        "provider.update",
        Some(12),
        Some(&raw_args),
        vec![7],
        |s| s.replace("SECRET_TOKEN_12345", "[REDACTED]"),
    );
    assert_eq!(summary.completed_count, 5);
    assert_eq!(summary.recent_keys.len(), 3);
    assert_eq!(
        summary.recent_keys,
        vec![
            "codecell:lin_utf8:step:2",
            "codecell:lin_utf8:step:3",
            "codecell:lin_utf8:step:4",
        ]
    );
    assert_eq!(summary.possibly_landed_call_ids, vec![7]);
    let args_sum = summary.blocked_call.args_summary.as_deref().unwrap();
    assert!(
        args_sum.len() <= MAX_ARGS_SUMMARY_BYTES,
        "len={}",
        args_sum.len()
    );
    assert!(!args_sum.contains("SECRET_TOKEN_12345"));
    assert!(args_sum.ends_with("… (truncated)"));
    // Also verify redaction when the secret sits at the start before truncation.
    let secret_first = format!("SECRET_TOKEN_12345 {}", "가나다🚀".repeat(120));
    let summary2 = store.abort_summary(
        "t1",
        "lin_utf8",
        5,
        "provider.update",
        Some(12),
        Some(&secret_first),
        Vec::new(),
        |s| s.replace("SECRET_TOKEN_12345", "[REDACTED]"),
    );
    let args_sum2 = summary2.blocked_call.args_summary.as_deref().unwrap();
    assert!(args_sum2.starts_with("[REDACTED] "));
    assert!(args_sum2.len() <= MAX_ARGS_SUMMARY_BYTES);
    assert!(!args_sum2.contains("SECRET_TOKEN_12345"));
    assert!(args_sum2.ends_with("… (truncated)"));
}

#[test]
fn pin_prevents_expiry_and_eviction_while_approval_is_open() {
    let store = CellJournalStore::with_limits(Duration::from_millis(1), 1);
    let args = json!({"x": 1});
    let fp = step_fingerprint("a.b", &args);
    // Pin first so the 1 ms TTL cannot expire between record_completed and pin_for_request
    // under CPU load.
    store.pin_for_request(
        "t1",
        "lin_pinned",
        "req_pin",
        Some(Instant::now() + Duration::from_secs(3600)),
    );
    store
        .record_completed(
            "t1",
            "lin_pinned",
            0,
            "a.b",
            fp,
            step_key("lin_pinned", 0),
            json!(1),
        )
        .unwrap();
    // Inserting another lineage must not evict the pinned lineage.
    store
        .record_completed(
            "t2",
            "lin_other",
            0,
            "c.d",
            step_fingerprint("c.d", &args),
            step_key("lin_other", 0),
            json!(2),
        )
        .unwrap();
    let hit = store.replay_or_admit("t1", "lin_pinned", 0, "a.b", &args);
    assert!(matches!(hit, ReplayDecision::ReplayHit { .. }));
    store.unpin_for_request("req_pin");
}

#[test]
fn line_preserving_redaction_keeps_exact_line_count() {
    let script = "const a = 1;\r\nconst tok = 'SECRET';\nconst b = 2;\nawait goat.call('x');";
    // Simulate a buggy redactor that injects newlines in replacement text.
    let redacted = redact_preserving_lines(script, |line| {
        line.replace("SECRET", "[REDACTED\nMULTILINE\r]")
    });
    assert_eq!(redacted.split('\n').count(), script.split('\n').count());
    assert!(!redacted.contains("SECRET"));
    assert_eq!(redacted.split('\n').nth(3), Some("await goat.call('x');"));
}

#[test]
fn ephemeral_script_store_scopes_by_thread_and_purges_immediately() {
    let store = EphemeralScriptStore::new();
    let id = store.insert("t1", "req_1", "const x = '[REDACTED]';".to_owned());
    assert!(id.starts_with("cblob_"));
    assert_eq!(
        store.get("t1", &id).as_deref(),
        Some("const x = '[REDACTED]';")
    );
    assert_eq!(store.get("t2", &id), None, "cross-thread read must fail");
    assert!(store.purge_request("req_1"));
    assert!(!store.purge_request("req_1"));
    assert_eq!(store.get("t1", &id), None);

    let id2 = store.insert("t1", "req_2", "line1\nline2".to_owned());
    let id3 = store.insert("t2", "req_3", "other".to_owned());
    store.purge_thread("t1");
    assert_eq!(store.get("t1", &id2), None);
    assert_eq!(store.get("t2", &id3).as_deref(), Some("other"));
}

#[cfg(unix)]
#[test]
fn durable_sqlite_journal_refuses_symlinks_enforces_0600_and_configures_wal_limits() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let open_dir = dir.path().join("open755");
    std::fs::create_dir(&open_dir).unwrap();
    std::fs::set_permissions(&open_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    // (a) Symlinked db_path, -wal, and -shm must fail closed.
    let target = open_dir.join("real.sqlite");
    std::fs::write(&target, b"").unwrap();
    let symlink_db = open_dir.join("link.sqlite");
    std::os::unix::fs::symlink(&target, &symlink_db).unwrap();
    assert!(
        CellJournalStore::open(&symlink_db).is_err(),
        "opening a symlinked journal db_path must fail closed"
    );

    let wal_target = open_dir.join("wal-target");
    std::fs::write(&wal_target, b"").unwrap();
    let db_with_wal_link = open_dir.join("wal_link.sqlite");
    let wal_link = open_dir.join("wal_link.sqlite-wal");
    std::os::unix::fs::symlink(&wal_target, &wal_link).unwrap();
    assert!(
        CellJournalStore::open(&db_with_wal_link).is_err(),
        "opening a journal with symlinked -wal sidecar must fail closed"
    );

    let shm_target = open_dir.join("shm-target");
    std::fs::write(&shm_target, b"").unwrap();
    let db_with_shm_link = open_dir.join("shm_link.sqlite");
    let shm_link = open_dir.join("shm_link.sqlite-shm");
    std::os::unix::fs::symlink(&shm_target, &shm_link).unwrap();
    assert!(
        CellJournalStore::open(&db_with_shm_link).is_err(),
        "opening a journal with symlinked -shm sidecar must fail closed"
    );

    // (b) Under 0755 dir, .sqlite, -wal, and -shm must all have mode & 0o077 == 0 (0o600).
    let db_path = open_dir.join("code_cell_journals.sqlite");
    let store = CellJournalStore::open(&db_path).unwrap();
    store.create_lineage("t1", "lin_perm");

    let db_mode = std::fs::metadata(&db_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        db_mode & 0o077,
        0,
        "journal .sqlite must not be group/world accessible (got {db_mode:o})"
    );
    for suffix in ["-wal", "-shm"] {
        let mut os = db_path.as_os_str().to_os_string();
        os.push(suffix);
        let sidecar = std::path::PathBuf::from(os);
        assert!(
            sidecar.exists(),
            "expected WAL sidecar {suffix} to exist while journal is open"
        );
        let sidecar_mode = std::fs::metadata(&sidecar).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            sidecar_mode & 0o077,
            0,
            "journal {suffix} sidecar must not be group/world accessible (got {sidecar_mode:o})"
        );
    }

    // (c) auto_vacuum = INCREMENTAL (2) and journal_size_limit = 67108864 (64 MiB).
    let conn = store.conn.lock().unwrap();
    let auto_vacuum: i64 = conn
        .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
        .unwrap();
    assert_eq!(
        auto_vacuum, 2,
        "expected PRAGMA auto_vacuum = INCREMENTAL (2)"
    );
    let journal_size_limit: i64 = conn
        .pragma_query_value(None, "journal_size_limit", |r| r.get(0))
        .unwrap();
    assert_eq!(
        journal_size_limit, 67_108_864,
        "expected PRAGMA journal_size_limit = 67108864 (64 MiB)"
    );
}

fn journal_wal_bytes(db: &std::path::Path) -> u64 {
    let mut wal = db.as_os_str().to_owned();
    wal.push("-wal");
    std::fs::metadata(wal).map_or(0, |meta| meta.len())
}

fn journal_pragma(store: &CellJournalStore, name: &str) -> i64 {
    store
        .conn
        .lock()
        .unwrap()
        .pragma_query_value(None, name, |r| r.get(0))
        .unwrap()
}

/// Forty lineages with a 16 KiB result each: about 160 pages once deleted.
fn fill_lineages(store: &CellJournalStore, thread_id: &str) {
    let big = "x".repeat(16 * 1024);
    for i in 0..40 {
        let lineage = format!("lin_{i}");
        let args = json!({"i": i});
        store
            .record_completed(
                thread_id,
                &lineage,
                0,
                "a.b",
                step_fingerprint("a.b", &args),
                step_key(&lineage, 0),
                json!(big),
            )
            .unwrap();
    }
}

fn steps_count(store: &CellJournalStore) -> i64 {
    store
        .conn
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM code_cell_steps", [], |r| r.get(0))
        .unwrap()
}

/// The freelist keeps at most the shared budget (5% of the file before the reclaim) and the file
/// itself shrank well below its peak.
fn assert_freelist_bounded(store: &CellJournalStore, peak_pages: i64) {
    let free = journal_pragma(store, "freelist_count");
    let pages = journal_pragma(store, "page_count");
    assert!(
        free <= peak_pages * 5 / 100 + 1,
        "freelist {free} of {pages} pages (peak {peak_pages})"
    );
    assert!(pages * 2 < peak_pages, "{pages} pages left of {peak_pages}");
}

#[test]
fn background_upkeep_sweeps_expired_lineages_and_reclaims_their_pages() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("code_cell_journals.sqlite");
    let peak;
    {
        let store = CellJournalStore::open(&db_path).unwrap();
        fill_lineages(&store, "t1");
        assert_eq!(steps_count(&store), 40);
        peak = journal_pragma(&store, "page_count");
        // A day later every lineage has expired.
        store
            .conn
            .lock()
            .unwrap()
            .execute("UPDATE code_cell_journals SET expires_at_ms = 0", [])
            .unwrap();
    }
    let store = CellJournalStore::open(&db_path).unwrap();
    assert_eq!(steps_count(&store), 40, "open does no optional work");
    store.background_upkeep();
    assert_eq!(steps_count(&store), 0, "expired steps are swept in batches");
    assert_freelist_bounded(&store, peak);
    assert_eq!(
        journal_wal_bytes(&db_path),
        0,
        "the WAL is truncated after the sweep"
    );
}

#[test]
fn purging_a_deleted_thread_reclaims_its_pages_and_truncates_the_wal() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("code_cell_journals.sqlite");
    let store = CellJournalStore::open(&db_path).unwrap();
    fill_lineages(&store, "gone");
    store.create_lineage("kept", "lin_kept");
    let peak = journal_pragma(&store, "page_count");
    store.begin_thread_delete("gone").unwrap();
    store.purge_fenced_thread("gone").unwrap();
    assert_eq!(steps_count(&store), 0);
    assert!(
        store.has_lineage("kept", "lin_kept"),
        "other threads keep their state"
    );
    assert_freelist_bounded(&store, peak);
    assert_eq!(journal_wal_bytes(&db_path), 0);
}

#[test]
fn a_legacy_journal_is_converted_off_the_open_path_and_keeps_its_steps() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("code_cell_journals.sqlite");
    let args = json!({"x": 1});
    {
        let store = CellJournalStore::open(&db_path).unwrap();
        store
            .record_completed(
                "t1",
                "lin_live",
                0,
                "a.b",
                step_fingerprint("a.b", &args),
                step_key("lin_live", 0),
                json!(42),
            )
            .unwrap();
    }
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("PRAGMA auto_vacuum = NONE; VACUUM;")
            .unwrap();
        let mode: i64 = conn
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, 0);
    }
    let store = CellJournalStore::open(&db_path).unwrap();
    assert_eq!(
        journal_pragma(&store, "auto_vacuum"),
        0,
        "open never runs the VACUUM"
    );
    store.background_upkeep();
    assert_eq!(journal_pragma(&store, "auto_vacuum"), 2);
    let hit = store.replay_or_admit("t1", "lin_live", 0, "a.b", &args);
    assert!(matches!(hit, ReplayDecision::ReplayHit { .. }));
}

#[test]
fn background_upkeep_removes_only_expired_lineages_never_by_the_lineage_cap() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("code_cell_journals.sqlite");
    {
        let store = CellJournalStore::open(&db_path).unwrap();
        for lineage in ["lin_a", "lin_b", "lin_c"] {
            store.create_lineage("t1", lineage);
        }
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE code_cell_journals SET expires_at_ms = 0 WHERE lineage_id = 'lin_a'",
                [],
            )
            .unwrap();
    }
    // Reopened with a cap below the live count: only the expired lineage goes.
    let store = CellJournalStore::open_with_limits(&db_path, Duration::from_secs(3600), 1).unwrap();
    store.background_upkeep();
    let live: i64 = store
        .conn
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM code_cell_journals", [], |r| r.get(0))
        .unwrap();
    assert_eq!(live, 2);
    assert!(store.has_lineage("t1", "lin_b"));
    assert!(store.has_lineage("t1", "lin_c"));
}

#[test]
fn eviction_stops_when_a_delete_cannot_remove_its_victim() {
    let store = CellJournalStore::with_limits(Duration::from_secs(3600), 1);
    store.create_lineage("t1", "lin_old");
    store
        .conn
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER keep_rows BEFORE DELETE ON code_cell_journals
             BEGIN SELECT RAISE(ABORT, 'kept'); END;",
        )
        .unwrap();
    let store = std::sync::Arc::new(store);
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let admitting = store.clone();
    std::thread::spawn(move || {
        admitting.create_lineage("t1", "lin_new");
        let _ = done_tx.send(());
    });
    assert!(
        done_rx.recv_timeout(Duration::from_secs(10)).is_ok(),
        "admission must not retry an undeletable victim forever"
    );
}

#[test]
fn startup_reconcile_purges_now_and_leaves_reclaim_to_the_background_upkeep() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("code_cell_journals.sqlite");
    let peak;
    {
        let store = CellJournalStore::open(&db_path).unwrap();
        fill_lineages(&store, "gone");
        peak = journal_pragma(&store, "page_count");
        store.begin_thread_delete("gone").unwrap();
    }
    let store = CellJournalStore::open(&db_path).unwrap();
    store.reconcile_fences(|_| false).unwrap();
    assert_eq!(steps_count(&store), 0, "the purge itself stays synchronous");
    assert!(
        journal_pragma(&store, "freelist_count") > peak / 2,
        "reconciliation does no optional reclaim"
    );
    store.background_upkeep();
    assert_freelist_bounded(&store, peak);
}

#[test]
fn a_shared_folder_gets_a_rollback_journal() {
    let dir = tempfile::tempdir().unwrap();
    goat2_host_kit::sqlite_journal::testing::opens_in_rollback(dir.path(), "cells.sqlite", |dir| {
        CellJournalStore::open(&dir.join("cells.sqlite")).unwrap();
    });
}

fn redact(text: &str) -> String {
    let text = text.replace("quoted\"live-value", "[REDACTED]");
    crate::secrets::redact::redact_text(&text)
}

/// JSON hides these from the rules: a quote in a registered value, the line break before a header, and a list, whose
/// field name stands before none of its values.
#[test]
fn a_calls_arguments_lose_secrets_that_json_would_hide() {
    let args = json!({
        "z": "the last field",
        "body": "first line\nAuthorization: Digest header-value-5512\nlast line",
        "deep": [{"note": "uses quoted\"live-value here"}],
        "tokens": ["plain-one", ["plain-two"], 4711],
        "apiKey": "plain-three",
        "session": {"title": "일정"},
        "includeSession": true,
    });
    let text = redacted_args(&args, redact);
    for secret in ["5512", "live-value", "plain-", "4711"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
    let read: Value = serde_json::from_str(&text).unwrap();
    let body = read["body"].as_str().unwrap();
    assert!(body.starts_with("first line\nAuthorization:") && body.ends_with("\nlast line"));
    // What is no secret stays readable: the person decides by it.
    assert_eq!(read["session"], json!({"title": "일정"}));
    assert_eq!(read["includeSession"], json!(true));
    assert_eq!(read["z"], "the last field");
    assert_eq!(redacted_args(&json!({}), redact), "{}");
}

/// Secrets go first and the cut comes second, wherever it falls, and it never splits a Korean character.
#[test]
fn an_approvals_arguments_are_cut_last_and_say_so() {
    let mark = "… (truncated)";
    let fits = json!({"prompt": "가".repeat(5_000)});
    assert_eq!(approval_args(&fits, redact), canonical_json(&fits));
    for before in 5_420..5_470 {
        let secret = "sk-abcdefgh12345678abcdefgh12345678";
        let prompt = format!("{} {secret} {}", "가".repeat(before), "나".repeat(9_000));
        let text = approval_args(&json!({ "prompt": prompt }), redact);
        assert!(text.len() <= MAX_APPROVAL_ARGS_BYTES && text.len() > MAX_APPROVAL_ARGS_BYTES - 4);
        assert!(
            text.ends_with(mark) && !text.contains("abcdefgh"),
            "{before}"
        );
    }
}

/// What a person cannot see any more still makes it another call, so one answer never covers both.
#[test]
fn calls_that_differ_behind_the_cut_are_different_calls() {
    let call = |end: &str| json!({"prompt": format!("{}{end}", "가".repeat(20_000))});
    assert_eq!(
        approval_args(&call("A"), redact),
        approval_args(&call("B"), redact)
    );
    assert_ne!(
        step_fingerprint("schedule.create", &call("A")),
        step_fingerprint("schedule.create", &call("B"))
    );
}
