use rusqlite::Connection;

use crate::cache::{
    CacheLifecycleOutcome, CachePhase, CacheQuiesceOutcome, CacheReadClass, CacheWriteClass,
};
use crate::cache_shell_ffi::types::{
    CacheShellConfig, CacheShellError, FfiAppGroupEntry, FfiFtsSearchQuery, FfiKvDurability,
    FfiKvWrite, FfiLegacyImportSources, FfiMigrationPhase, FfiShellCard, FfiShellCardCountFilter,
    FfiShellCardDelta, FfiShellCardKey, FfiShellCardPageQuery, default_cache_shell_config,
};
use crate::cache_shell_ffi::{
    CONVERSATION_SCHEMA_VERSION, CacheShellHandle, SHELL_STORE_FILENAME, guard_result,
};

fn make_ffi_card(env: &str, thread: &str, title: &str, ts: i64) -> FfiShellCard {
    FfiShellCard {
        environment_id: env.into(),
        thread_id: thread.into(),
        kind: "thread".into(),
        title: title.into(),
        subtitle: "subtitle snippet".into(),
        project_id: "proj-1".into(),
        status: "active".into(),
        owned: true,
        unread_count: 1,
        sort_ts_ms: ts,
        json_blob: "{}".into(),
    }
}

#[test]
fn cache_shell_handle_lazy_open_suspension_and_lazy_reopen_lifecycle() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("conversations.sqlite");
    let handle = CacheShellHandle::from_conversations_path(
        conv_path.to_string_lossy().into_owned(),
        default_cache_shell_config(),
    )
    .expect("create handle");

    assert!(handle.path().ends_with(SHELL_STORE_FILENAME));
    // Lazy open: zero open connections and no file yet.
    assert_eq!(handle.open_connection_count(), 0);
    assert_eq!(handle.phase(), CachePhase::Active);
    assert_eq!(handle.generation(), 1);
    assert!(!handle.stats().opened);

    // First write opens sibling store lazily.
    handle
        .kv_set(
            1,
            CacheWriteClass::Optional,
            FfiKvWrite {
                namespace: "ui".into(),
                key: "route".into(),
                value: "/home".into(),
                durability: FfiKvDurability::Volatile,
                expires_at_ms: None,
                updated_at_ms: 100,
            },
        )
        .expect("kv_set");
    assert!(handle.open_connection_count() >= 1);
    assert!(handle.stats().opened);
    // conversations.sqlite was never touched!
    assert!(!conv_path.exists());

    // pause_writes refuses optional/speculative, admits essential/required.
    let paused = handle.pause_writes(1);
    assert_eq!(paused.outcome, CacheLifecycleOutcome::Applied);
    assert_eq!(paused.phase, CachePhase::Quiescing);
    assert!(matches!(
        handle.kv_get(
            1,
            CacheReadClass::Speculative,
            "ui".into(),
            "route".into(),
            200
        ),
        Err(CacheShellError::Paused)
    ));
    assert_eq!(
        handle
            .kv_get(
                1,
                CacheReadClass::Required,
                "ui".into(),
                "route".into(),
                200
            )
            .expect("required read")
            .expect("entry")
            .value,
        "/home"
    );

    // quiesce_and_close drops every SQLite connection to 0 (0xdead10cc safe).
    let quiesce = handle.quiesce_and_close(1, 200);
    assert_eq!(quiesce.outcome, CacheQuiesceOutcome::Closed);
    assert_eq!(quiesce.open_connections_after, 0);
    assert_eq!(quiesce.active_transactions_after, 0);
    assert_eq!(handle.open_connection_count(), 0);
    assert_eq!(handle.phase(), CachePhase::Quiescent);
    assert!(matches!(
        handle.kv_get(
            1,
            CacheReadClass::Required,
            "ui".into(),
            "route".into(),
            200
        ),
        Err(CacheShellError::Suspended)
    ));

    // will_enter_foreground bumps generation to 2 and arms lazy reopen (still 0 connections!).
    let resumed = handle.will_enter_foreground();
    assert_eq!(resumed.generation, 2);
    assert_eq!(resumed.outcome, CacheLifecycleOutcome::Applied);
    assert_eq!(resumed.phase, CachePhase::Resuming);
    assert_eq!(handle.open_connection_count(), 0);

    // Stale generation 1 is rejected.
    assert!(matches!(
        handle.kv_get(
            1,
            CacheReadClass::Required,
            "ui".into(),
            "route".into(),
            200
        ),
        Err(CacheShellError::StaleGeneration {
            submitted: 1,
            current: 2
        })
    ));

    // Foreground read under gen 2 lazily reopens and reads persisted data.
    let got = handle
        .kv_get(
            2,
            CacheReadClass::Required,
            "ui".into(),
            "route".into(),
            200,
        )
        .expect("lazy reopen read")
        .expect("entry");
    assert_eq!(got.value, "/home");
    assert_eq!(handle.phase(), CachePhase::Active);
    assert!(handle.open_connection_count() >= 2);

    // trim_memory drops idle readers while staying Active.
    let trimmed = handle.trim_memory().expect("trim_memory");
    assert!(trimmed >= 1);

    // shutdown closes permanently.
    let shut = handle.shutdown();
    assert_eq!(shut.open_connections_after, 0);
    assert_eq!(handle.phase(), CachePhase::Closed);
    assert!(matches!(
        handle.kv_get(
            2,
            CacheReadClass::Required,
            "ui".into(),
            "route".into(),
            200
        ),
        Err(CacheShellError::Closed)
    ));
}

#[test]
fn cache_shell_handle_exercises_cards_fts_kv_and_legacy_import_end_to_end() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = CacheShellHandle::new(
        dir.path()
            .join(SHELL_STORE_FILENAME)
            .to_string_lossy()
            .into_owned(),
        default_cache_shell_config(),
    )
    .expect("new");
    let generation = handle.generation();

    // Upsert & keyset page + counts + delta + atomic sync.
    assert_eq!(
        handle
            .cards_upsert(
                generation,
                CacheWriteClass::Essential,
                vec![
                    make_ffi_card("env-1", "t1", "Rust SQLite FTS5", 100),
                    make_ffi_card("env-1", "t2", "Swift UniFFI Binding", 200),
                    make_ffi_card("env-2", "t3", "Kotlin Android Bridge", 300),
                ],
            )
            .expect("upsert"),
        3
    );

    let page1 = handle
        .cards_query_page(
            generation,
            CacheReadClass::Required,
            FfiShellCardPageQuery {
                environment_id: None,
                kind: None,
                status: None,
                owned_only: true,
                cursor: None,
                limit: Some(2),
            },
        )
        .expect("page1");
    assert_eq!(page1.items.len(), 2);
    assert!(page1.has_more);
    assert_eq!(page1.items[0].thread_id, "t3");

    let page2 = handle
        .cards_query_page(
            generation,
            CacheReadClass::Required,
            FfiShellCardPageQuery {
                environment_id: None,
                kind: None,
                status: None,
                owned_only: true,
                cursor: page1.next_cursor,
                limit: Some(2),
            },
        )
        .expect("page2");
    assert_eq!(page2.items.len(), 1);
    assert!(!page2.has_more);
    assert_eq!(page2.items[0].thread_id, "t1");

    let counts = handle
        .cards_counts(
            generation,
            CacheReadClass::Required,
            FfiShellCardCountFilter {
                environment_id: None,
                kind: None,
                owned_only: false,
            },
        )
        .expect("counts");
    assert_eq!(counts.total, 3);
    assert_eq!(counts.unread_total, 3);

    // FTS5 search including adversarial syntax returns clean results.
    let hits = handle
        .fts_search(
            generation,
            CacheReadClass::Required,
            FfiFtsSearchQuery {
                query: "SQLite FTS5".into(),
                environment_id: Some("env-1".into()),
                kind: None,
                owned_only: true,
                limit: Some(10),
            },
        )
        .expect("fts");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].thread_id, "t1");
    handle
        .fts_verify_integrity(generation, CacheWriteClass::Essential)
        .expect("fts integrity");

    // Delta delete & atomic sync.
    let delta = handle
        .cards_apply_delta(
            generation,
            CacheWriteClass::Essential,
            FfiShellCardDelta {
                upserts: vec![],
                deletes: vec![FfiShellCardKey {
                    environment_id: "env-1".into(),
                    thread_id: "t1".into(),
                }],
                prune_environment_id: None,
                prune_before_ts_ms: None,
            },
        )
        .expect("delta");
    assert_eq!(delta.deleted, 1);

    // Legacy import through FFI with App Group entry & empty legacy DB.
    let legacy_db = dir.path().join("goat-hot-shell.db");
    let conn = Connection::open(&legacy_db).expect("open legacy");
    conn.execute_batch(
        "CREATE TABLE hot_shell_kv (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL, updated_at INTEGER NOT NULL) WITHOUT ROWID;
         INSERT INTO hot_shell_kv VALUES ('goat.catalog.metadata.v2', '{}', 10);",
    )
    .expect("seed legacy");
    drop(conn);

    let report = handle
        .legacy_import_run(
            generation,
            FfiLegacyImportSources {
                hot_shell_db_path: Some(legacy_db.to_string_lossy().into_owned()),
                client_db_path: None,
                conversations_db_path: None,
                thread_outbox_dir: None,
                app_group_entries: vec![FfiAppGroupEntry {
                    key: "ag.1".into(),
                    value: "v1".into(),
                }],
            },
            500,
        )
        .expect("legacy_import_run");
    assert_eq!(
        report.phase,
        Some(FfiMigrationPhase::ImportedPendingCleanup)
    );
    assert_eq!(report.imported_kv_entries, 2);
    let done = handle
        .legacy_import_confirm_cleanup(generation, 600)
        .expect("confirm");
    assert_eq!(done.phase, Some(FfiMigrationPhase::Complete));

    // KV stats use octet_length and durable metadata survives clear_volatile.
    let stats = handle
        .kv_stats(generation, CacheReadClass::Required, None, 700)
        .expect("kv_stats");
    assert!(stats.durable_entries >= 4);
    assert!(stats.durable_bytes > 0);
}

#[test]
fn cache_shell_handle_contains_panics_and_validates_config() {
    const SENTINEL: &str = "SECRET_PANIC_TOKEN_777";
    let err = guard_result::<()>(|| panic!("boom {SENTINEL}")).expect_err("panic caught");
    assert!(matches!(err, CacheShellError::Internal { .. }));
    assert!(!err.to_string().contains(SENTINEL));

    assert_eq!(CONVERSATION_SCHEMA_VERSION, 4);
    assert!(matches!(
        CacheShellHandle::new(String::new(), default_cache_shell_config()),
        Err(CacheShellError::InvalidInput { .. })
    ));
    let bad = CacheShellConfig {
        max_readers: 0,
        ..Default::default()
    };
    assert!(matches!(
        CacheShellHandle::new("/tmp/shell-store.sqlite".into(), bad),
        Err(CacheShellError::InvalidConfig { .. })
    ));
}

#[test]
fn cache_shell_handle_stale_quiesce_reports_real_open_handles_and_rejects_generation_overflow() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = CacheShellHandle::new(
        dir.path()
            .join(SHELL_STORE_FILENAME)
            .to_string_lossy()
            .into_owned(),
        default_cache_shell_config(),
    )
    .expect("new");

    // Open writer + reader so live handle count is >= 2.
    handle
        .kv_set(
            1,
            CacheWriteClass::Essential,
            FfiKvWrite {
                namespace: "ns".into(),
                key: "k".into(),
                value: "v".into(),
                durability: FfiKvDurability::Durable,
                expires_at_ms: None,
                updated_at_ms: 10,
            },
        )
        .expect("set");
    let _ = handle
        .kv_get(1, CacheReadClass::Required, "ns".into(), "k".into(), 10)
        .expect("get");
    let live = handle.open_connection_count();
    assert!(live >= 2);

    // Stale quiesce_and_close(0, 0) MUST report actual open handle count, never synthetic 0.
    let stale_q = handle.quiesce_and_close(0, 0);
    assert_eq!(stale_q.outcome, CacheQuiesceOutcome::Stale);
    assert_eq!(stale_q.open_connections_after, live);

    // Stale background_time_expiring while Active MUST also report actual open handle count.
    let stale_exp = handle.background_time_expiring();
    assert_eq!(stale_exp.outcome, CacheQuiesceOutcome::Stale);
    assert_eq!(stale_exp.open_connections_after, live);

    // Generation above i64::MAX (including u64::MAX) MUST be rejected cleanly with zero overflow panic.
    let overflow_q = handle.quiesce_and_close(u64::MAX, 0);
    assert_eq!(overflow_q.outcome, CacheQuiesceOutcome::Stale);
    assert_eq!(overflow_q.open_connections_after, live);
    assert_eq!(handle.generation(), 1);
    let fg = handle.will_enter_foreground();
    assert_eq!(fg.generation, 1);
    assert_eq!(fg.outcome, CacheLifecycleOutcome::NoChange);
}

#[test]
fn quiesce_and_shutdown_signal_store_immediately_without_stalling_behind_shell_writer() {
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().expect("tempdir");
    let mut cfg = default_cache_shell_config();
    cfg.drain_budget_ms = 25;
    let handle = CacheShellHandle::new(
        dir.path()
            .join(SHELL_STORE_FILENAME)
            .to_string_lossy()
            .into_owned(),
        cfg,
    )
    .expect("new");

    // Materialize the store first.
    handle
        .kv_set(
            1,
            CacheWriteClass::Essential,
            FfiKvWrite {
                namespace: "ns".into(),
                key: "k1".into(),
                value: "v1".into(),
                durability: FfiKvDurability::Durable,
                expires_at_ms: None,
                updated_at_ms: 10,
            },
        )
        .expect("seed kv");

    // Block `goat-shell-writer` inside an in-flight job, and verify `quiesce_and_close(1, 0)`
    // transitions the store to Closed immediately at t = 0 (zero wait behind the worker) and
    // rejects subsequent writes from that worker immediately.
    let started = Arc::new((Mutex::new(false), Condvar::new()));
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let s2 = Arc::clone(&started);
    let r2 = Arc::clone(&release);
    let h_clone = Arc::clone(&handle);
    handle.shell_write_queue().enqueue(move || {
        {
            let (m, cv) = &*s2;
            let mut g = m.lock().expect("lock");
            *g = true;
            cv.notify_all();
        }
        let (m, cv) = &*r2;
        let mut g = m.lock().expect("lock");
        while !*g {
            let (ng, _) = cv.wait_timeout(g, Duration::from_secs(5)).expect("wait");
            g = ng;
        }
        // Once released, any follow-up write must be rejected because quiesce already closed store.
        let _ = h_clone.kv_set(
            1,
            CacheWriteClass::Optional,
            FfiKvWrite {
                namespace: "ns".into(),
                key: "after_quiesce".into(),
                value: "must_fail".into(),
                durability: FfiKvDurability::Volatile,
                expires_at_ms: None,
                updated_at_ms: 20,
            },
        );
    });

    // Wait for worker job to become in-flight.
    {
        let (m, cv) = &*started;
        let mut g = m.lock().expect("lock");
        while !*g {
            g = cv.wait(g).expect("wait");
        }
    }

    // `quiesce_and_close(1, 0)` MUST close the store immediately without waiting on the blocked
    // shell writer job!
    let t0 = Instant::now();
    let report = handle.quiesce_and_close(1, 0);
    assert!(
        t0.elapsed() < Duration::from_millis(250),
        "quiesce_and_close(1, 0) must not stall behind in-flight shell writer: {:?}",
        t0.elapsed()
    );
    assert_eq!(report.outcome, CacheQuiesceOutcome::Closed);
    assert_eq!(report.open_connections_after, 0);

    // `shutdown()` MUST also remain bounded by `drain_budget_ms` and never join unboundedly while
    // the worker job is blocked.
    let t1 = Instant::now();
    let shut = handle.shutdown();
    assert!(
        t1.elapsed() < Duration::from_millis(250),
        "shutdown() must never stall unboundedly behind a blocked shell writer: {:?}",
        t1.elapsed()
    );
    assert_eq!(shut.open_connections_after, 0);

    // Unblock worker so thread exits cleanly.
    {
        let (m, cv) = &*release;
        let mut g = m.lock().expect("lock");
        *g = true;
        cv.notify_all();
    }
}

#[test]
fn run_serialized_sync_marks_in_flight_so_clear_queued_cannot_wake_waiters_early() {
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().expect("tempdir");
    let handle = CacheShellHandle::new(
        dir.path()
            .join("shell_sync_inflight.sqlite")
            .to_string_lossy()
            .into_owned(),
        default_cache_shell_config(),
    )
    .expect("handle");

    // 1. Block `goat-shell-writer` inside job #1, enqueue job #2 behind it, then release job #1
    //    only AFTER a thread is waiting on `run_serialized_sync` — or simpler: block job #1 so
    //    job #2 stays queued, wait until job #1 finishes, no — let job #1 notify a thread that
    //    calls `run_serialized_sync`, which acquires `serial` right after job #1 and pops job #2!
    let j1_gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
    let j2_gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
    let queue = handle.shell_write_queue();

    let g1 = Arc::clone(&j1_gate);
    queue.enqueue(move || {
        let (m, cv) = &*g1;
        let mut st = m.lock().expect("g1");
        st.0 = true;
        cv.notify_all();
        while !st.1 {
            let (next, _) = cv.wait_timeout(st, Duration::from_secs(5)).expect("wait");
            st = next;
        }
    });
    // Wait until job #1 is in-flight on the worker thread.
    {
        let (m, cv) = &*j1_gate;
        let mut st = m.lock().expect("g1");
        while !st.0 {
            st = cv.wait(st).expect("wait j1 started");
        }
    }

    // Enqueue job #2 while job #1 holds `serial`.
    let g2 = Arc::clone(&j2_gate);
    queue.enqueue(move || {
        let (m, cv) = &*g2;
        let mut st = m.lock().expect("g2");
        st.0 = true;
        cv.notify_all();
        while !st.1 {
            let (next, _) = cv.wait_timeout(st, Duration::from_secs(5)).expect("wait");
            st = next;
        }
    });

    // Spawn a `run_serialized_sync` caller waiting on `serial`, then release job #1.
    let q_sync = Arc::clone(&queue);
    let sync_thread = std::thread::spawn(move || {
        q_sync.run_serialized_sync(|| ());
    });
    {
        let (m, cv) = &*j1_gate;
        let mut st = m.lock().expect("g1");
        st.1 = true;
        cv.notify_all();
    }

    // Wait until job #2 starts running (whether popped by `run_serialized_sync` or worker).
    {
        let (m, cv) = &*j2_gate;
        let mut st = m.lock().expect("g2");
        while !st.0 {
            st = cv.wait(st).expect("wait j2 started");
        }
    }

    // While job #2 is still running, `clear_queued()` MUST NOT mark it idle or complete!
    queue.clear_queued();
    assert!(
        !queue.wait_idle_until(Instant::now() + Duration::from_millis(25)),
        "wait_idle_until must stay false while popped job is still executing"
    );
    assert!(
        !queue.wait_drained_until_while(Instant::now() + Duration::from_millis(25), || true),
        "wait_drained_until_while must stay false while popped job is still executing"
    );

    // Release job #2 and verify waiters succeed immediately.
    {
        let (m, cv) = &*j2_gate;
        let mut st = m.lock().expect("g2");
        st.1 = true;
        cv.notify_all();
    }
    sync_thread.join().expect("join sync");
    assert!(queue.wait_idle_until(Instant::now() + Duration::from_secs(1)));
    assert!(queue.wait_drained_until_while(Instant::now() + Duration::from_secs(1), || true));
}

#[test]
fn shell_write_queue_coalesces_consecutive_upsert_cards_and_preserves_fifo_barriers() {
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().expect("tempdir");
    let handle = CacheShellHandle::new(
        dir.path()
            .join("shell_coalesce.sqlite")
            .to_string_lossy()
            .into_owned(),
        default_cache_shell_config(),
    )
    .expect("handle");
    let queue = handle.shell_write_queue();
    let generation = handle.generation();

    // Hold the worker busy on an in-flight barrier so subsequent UpsertCards & barriers queue up.
    let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
    let g_worker = Arc::clone(&gate);
    queue.enqueue(move || {
        let (m, cv) = &*g_worker;
        let mut st = m.lock().expect("gate");
        st.0 = true;
        cv.notify_all();
        while !st.1 {
            let (next, _) = cv.wait_timeout(st, Duration::from_secs(5)).expect("wait");
            st = next;
        }
    });
    {
        let (m, cv) = &*gate;
        let mut st = m.lock().expect("gate");
        while !st.0 {
            st = cv.wait(st).expect("wait busy");
        }
    }

    // Track exact execution order and coalesced batch sizes.
    let log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    // Phase 1: Three consecutive UpsertCards / UpsertCard calls with repeated (env, thread) keys.
    // Must coalesce into ONE batch containing (env-1, t1)=v3, (env-1, t2)=v2, (env-2, t3)=v1.
    let h1 = Arc::clone(&handle);
    let l1 = Arc::clone(&log);
    queue.enqueue_upsert_cards(
        vec![
            make_ffi_card("env-1", "t1", "t1-v1", 100),
            make_ffi_card("env-1", "t2", "t2-v1", 110),
            make_ffi_card("env-1", "t1", "t1-v2", 120),
        ],
        move |batch| {
            l1.lock()
                .expect("log")
                .push(format!("upsert_pre:{}", batch.len()));
            h1.cards_upsert(generation, CacheWriteClass::Essential, batch)
                .expect("upsert pre");
        },
    );

    let h2 = Arc::clone(&handle);
    let l2 = Arc::clone(&log);
    queue.enqueue_upsert_card(make_ffi_card("env-1", "t1", "t1-v3", 130), move |batch| {
        l2.lock()
            .expect("log")
            .push(format!("upsert_pre:{}", batch.len()));
        h2.cards_upsert(generation, CacheWriteClass::Essential, batch)
            .expect("upsert pre");
    });

    let h3 = Arc::clone(&handle);
    let l3 = Arc::clone(&log);
    queue.enqueue_upsert_cards(
        vec![
            make_ffi_card("env-1", "t2", "t2-v2", 140),
            make_ffi_card("env-2", "t3", "t3-v1", 150),
        ],
        move |batch| {
            l3.lock()
                .expect("log")
                .push(format!("upsert_pre:{}", batch.len()));
            h3.cards_upsert(generation, CacheWriteClass::Essential, batch)
                .expect("upsert pre");
        },
    );

    // Phase 2: FIFO DeleteCard barrier for (env-1, t1) — must run AFTER Phase 1 so t1 is deleted
    // and never resurrected by Phase 1.
    let h_del = Arc::clone(&handle);
    let l_del = Arc::clone(&log);
    queue.enqueue(move || {
        l_del.lock().expect("log").push("delete:t1".into());
        assert!(
            h_del
                .cards_delete(
                    generation,
                    CacheWriteClass::Essential,
                    "env-1".into(),
                    "t1".into(),
                )
                .expect("delete t1")
        );
    });

    // Phase 3: Post-delete UpsertCards — must NOT coalesce with Phase 1 across DeleteCard barrier!
    // Must coalesce with each other into ONE post-delete batch.
    let h4 = Arc::clone(&handle);
    let l4 = Arc::clone(&log);
    queue.enqueue_upsert_card(make_ffi_card("env-1", "t4", "t4-v1", 200), move |batch| {
        l4.lock()
            .expect("log")
            .push(format!("upsert_post_del:{}", batch.len()));
        h4.cards_upsert(generation, CacheWriteClass::Essential, batch)
            .expect("upsert post del");
    });
    let h5 = Arc::clone(&handle);
    let l5 = Arc::clone(&log);
    queue.enqueue_upsert_cards(
        vec![make_ffi_card("env-1", "t4", "t4-v2", 210)],
        move |batch| {
            l5.lock()
                .expect("log")
                .push(format!("upsert_post_del:{}", batch.len()));
            h5.cards_upsert(generation, CacheWriteClass::Essential, batch)
                .expect("upsert post del");
        },
    );

    // Phase 4: FIFO CardsReset / SyncEnvironmentCards barrier for env-1 (replaces all env-1 cards
    // with only t5). Must run AFTER Phase 3 so t2 and t4 are pruned and never resurrected.
    let h_sync = Arc::clone(&handle);
    let l_sync = Arc::clone(&log);
    queue.enqueue(move || {
        l_sync.lock().expect("log").push("cards_reset:env-1".into());
        h_sync
            .cards_sync_environment(
                generation,
                CacheWriteClass::Essential,
                "env-1".into(),
                None,
                vec![make_ffi_card("env-1", "t5", "t5-sync", 300)],
            )
            .expect("sync env-1");
    });

    // Phase 5: Post-reset UpsertCards (updating t5 and re-creating t1 after reset).
    let h6 = Arc::clone(&handle);
    let l6 = Arc::clone(&log);
    queue.enqueue_upsert_card(
        make_ffi_card("env-1", "t5", "t5-post-reset", 310),
        move |batch| {
            l6.lock()
                .expect("log")
                .push(format!("upsert_post_reset:{}", batch.len()));
            h6.cards_upsert(generation, CacheWriteClass::Essential, batch)
                .expect("upsert post reset");
        },
    );
    let h7 = Arc::clone(&handle);
    let l7 = Arc::clone(&log);
    queue.enqueue_upsert_card(
        make_ffi_card("env-1", "t1", "t1-reborn", 320),
        move |batch| {
            l7.lock()
                .expect("log")
                .push(format!("upsert_post_reset:{}", batch.len()));
            h7.cards_upsert(generation, CacheWriteClass::Essential, batch)
                .expect("upsert post reset");
        },
    );

    // Release gate and drain through a synchronous flush barrier (`run_serialized_sync`).
    {
        let (m, cv) = &*gate;
        let mut st = m.lock().expect("gate");
        st.1 = true;
        cv.notify_all();
    }
    let l_flush = Arc::clone(&log);
    queue.run_serialized_sync(move || {
        l_flush.lock().expect("log").push("flush_barrier".into());
    });
    assert!(queue.wait_drained_until_while(Instant::now() + Duration::from_secs(2), || true));

    // Verify exact coalesced batch counts and strict FIFO barrier ordering.
    let recorded = log.lock().expect("log").clone();
    assert_eq!(
        recorded,
        vec![
            "upsert_pre:3",
            "delete:t1",
            "upsert_post_del:1",
            "cards_reset:env-1",
            "upsert_post_reset:2",
            "flush_barrier",
        ]
    );

    // Verify final SQLite state reflects newest coalesced values and every FIFO barrier.
    assert_eq!(
        handle
            .cards_get(
                generation,
                CacheReadClass::Required,
                "env-1".into(),
                "t1".into()
            )
            .expect("get t1")
            .expect("t1 reborn")
            .title,
        "t1-reborn"
    );
    assert!(
        handle
            .cards_get(
                generation,
                CacheReadClass::Required,
                "env-1".into(),
                "t2".into()
            )
            .expect("get t2")
            .is_none(),
        "t2 must remain pruned by cards_reset barrier"
    );
    assert!(
        handle
            .cards_get(
                generation,
                CacheReadClass::Required,
                "env-1".into(),
                "t4".into()
            )
            .expect("get t4")
            .is_none(),
        "t4 must remain pruned by cards_reset barrier"
    );
    assert_eq!(
        handle
            .cards_get(
                generation,
                CacheReadClass::Required,
                "env-1".into(),
                "t5".into()
            )
            .expect("get t5")
            .expect("t5 exists")
            .title,
        "t5-post-reset"
    );
    assert_eq!(
        handle
            .cards_get(
                generation,
                CacheReadClass::Required,
                "env-2".into(),
                "t3".into()
            )
            .expect("get t3")
            .expect("t3 exists")
            .title,
        "t3-v1"
    );
}

#[test]
fn shell_write_queue_caps_coalesced_batch_at_max_ops_without_dropping_cards() {
    use goat2_client_cache::shell_cards::MAX_SHELL_CARD_BATCH_OPS;
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    let dir = tempfile::tempdir().expect("tempdir");
    let handle = CacheShellHandle::new(
        dir.path()
            .join("shell_coalesce_cap.sqlite")
            .to_string_lossy()
            .into_owned(),
        default_cache_shell_config(),
    )
    .expect("handle");
    let queue = handle.shell_write_queue();

    // Hold worker busy so batches queue up.
    let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
    let g_worker = Arc::clone(&gate);
    queue.enqueue(move || {
        let (m, cv) = &*g_worker;
        let mut st = m.lock().expect("gate");
        st.0 = true;
        cv.notify_all();
        while !st.1 {
            let (next, _) = cv.wait_timeout(st, Duration::from_secs(5)).expect("wait");
            st = next;
        }
    });
    {
        let (m, cv) = &*gate;
        let mut st = m.lock().expect("gate");
        while !st.0 {
            st = cv.wait(st).expect("wait busy");
        }
    }

    let seen_batches: Arc<Mutex<Vec<usize>>> = Arc::new(Mutex::new(Vec::new()));

    // Fill tail batch right up to MAX_SHELL_CARD_BATCH_OPS (2,000).
    let full_batch: Vec<FfiShellCard> = (0..MAX_SHELL_CARD_BATCH_OPS)
        .map(|i| make_ffi_card("env-1", &format!("t-{i}"), "v1", i as i64))
        .collect();
    let s1 = Arc::clone(&seen_batches);
    queue.enqueue_upsert_cards(full_batch, move |batch| {
        s1.lock().expect("seen").push(batch.len());
    });

    // Updating an already-present key MUST still coalesce in-place without spilling a second batch.
    let s2 = Arc::clone(&seen_batches);
    queue.enqueue_upsert_card(make_ffi_card("env-1", "t-0", "v2", 9_999), move |batch| {
        assert_eq!(
            batch.iter().find(|c| c.thread_id == "t-0").unwrap().title,
            "v2"
        );
        s2.lock().expect("seen").push(batch.len());
    });

    // Adding a brand-new 2,001st distinct key MUST spill cleanly into a second batch <= MAX_SHELL_CARD_BATCH_OPS.
    let s3 = Arc::clone(&seen_batches);
    queue.enqueue_upsert_card(
        make_ffi_card("env-1", "t-overflow", "overflow", 10_000),
        move |batch| {
            s3.lock().expect("seen").push(batch.len());
        },
    );

    // Empty batch is ignored as a no-op.
    let s4 = Arc::clone(&seen_batches);
    queue.enqueue_upsert_cards(Vec::new(), move |batch| {
        s4.lock().expect("seen").push(batch.len());
    });

    {
        let (m, cv) = &*gate;
        let mut st = m.lock().expect("gate");
        st.1 = true;
        cv.notify_all();
    }
    queue.run_serialized_sync(|| ());

    assert_eq!(
        *seen_batches.lock().expect("seen"),
        vec![MAX_SHELL_CARD_BATCH_OPS, 1]
    );
}
