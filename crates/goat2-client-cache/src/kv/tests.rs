use std::sync::Arc;

use rusqlite::Connection;
use rusqlite::config::DbConfig;

use crate::kv::{
    self, KvDurability, KvWrite, MAX_KV_BATCH_OPS, SiblingDbEngine, kv_schema_sql,
    ops::utf8_prefix_upper_bound,
};
use crate::sibling_store::{SHELL_STORE_FILENAME, SchemaHook};
use crate::{
    CacheConfig, CacheError, LifecycleOutcome, Phase, QuiesceOutcome, ReadClass, WriteClass,
};

struct KvOnlySchema;

impl SchemaHook for KvOnlySchema {
    fn schema_version(&self) -> i64 {
        1
    }

    fn apply_schema(&self, conn: &Connection) -> Result<(), CacheError> {
        conn.execute_batch(kv_schema_sql())?;
        Ok(())
    }
}

fn mem_kv_conn() -> Connection {
    let conn = Connection::open_in_memory().expect("in-memory sqlite");
    conn.execute_batch(kv_schema_sql()).expect("kv schema");
    conn
}

#[test]
fn kv_ttl_batch_get_and_purge_expired_are_exact_at_boundary() {
    let conn = mem_kv_conn();
    let writes = vec![
        KvWrite {
            namespace: "cache".into(),
            key: "a".into(),
            value: "live-no-ttl".into(),
            durability: KvDurability::Volatile,
            expires_at_ms: None,
            updated_at_ms: 100,
        },
        KvWrite {
            namespace: "cache".into(),
            key: "b".into(),
            value: "expires-at-500".into(),
            durability: KvDurability::Volatile,
            expires_at_ms: Some(500),
            updated_at_ms: 100,
        },
        KvWrite {
            namespace: "cache".into(),
            key: "c".into(),
            value: "expires-at-501".into(),
            durability: KvDurability::Volatile,
            expires_at_ms: Some(501),
            updated_at_ms: 100,
        },
    ];
    assert_eq!(kv::set_batch(&conn, &writes).expect("set_batch"), 3);

    // At now=499, all three are visible.
    assert!(kv::get(&conn, "cache", "b", 499).expect("get").is_some());
    // At now=500, b is expired (expires_at_ms <= now_ms), c is still live.
    assert!(kv::get(&conn, "cache", "b", 500).expect("get").is_none());
    assert!(kv::get(&conn, "cache", "c", 500).expect("get").is_some());

    let batch = kv::get_batch(
        &conn,
        "cache",
        &["c".into(), "b".into(), "a".into(), "missing".into()],
        500,
    )
    .expect("get_batch");
    let keys: Vec<&str> = batch.iter().map(|e| e.key.as_str()).collect();
    assert_eq!(keys, vec!["a", "c"]);

    // Active purge deletes only rows with expires_at_ms <= 500.
    assert_eq!(kv::purge_expired(&conn, 500).expect("purge"), 1);
    assert_eq!(kv::purge_expired(&conn, 500).expect("purge again"), 0);
    assert!(kv::get(&conn, "cache", "c", 500).expect("c live").is_some());
}

#[test]
fn kv_prefix_scan_uses_exact_utf8_range_and_handles_wildcards_and_unicode() {
    let conn = mem_kv_conn();
    let entries = [
        ("goat2:shell-index:env1", "hdr"),
        ("goat2:shell-index:env1:0", "c0"),
        ("goat2:shell-index:env1:1", "c1"),
        ("goat2:shell-index:env2", "other"),
        ("100%_exact\\key", "wild"),
        ("100X_exact\\key", "not-wild"),
        ("한글:alpha", "k1"),
        ("한글:beta", "k2"),
        ("한글_other", "k3"),
    ];
    for (k, v) in entries {
        kv::set(
            &conn,
            &KvWrite {
                namespace: "ns".into(),
                key: k.into(),
                value: v.into(),
                durability: KvDurability::Volatile,
                expires_at_ms: None,
                updated_at_ms: 10,
            },
        )
        .expect("set");
    }

    let env1 = kv::prefix_scan(&conn, "ns", "goat2:shell-index:env1:", None, 100).expect("scan");
    let env1_keys: Vec<&str> = env1.iter().map(|e| e.key.as_str()).collect();
    assert_eq!(
        env1_keys,
        vec!["goat2:shell-index:env1:0", "goat2:shell-index:env1:1"]
    );

    // SQL LIKE wildcards `%`, `_`, `\` are matched literally without false positives.
    let wild = kv::prefix_scan(&conn, "ns", "100%_", None, 100).expect("wild");
    assert_eq!(wild.len(), 1);
    assert_eq!(wild[0].key, "100%_exact\\key");

    // Multi-byte UTF-8 prefix scan.
    let ko = kv::prefix_scan(&conn, "ns", "한글:", Some(1), 100).expect("ko");
    assert_eq!(ko.len(), 1);
    assert_eq!(ko[0].key, "한글:alpha");

    // Surrogate gap & max scalar edge cases for utf8_prefix_upper_bound.
    assert_eq!(
        utf8_prefix_upper_bound("\u{D7FF}").as_deref(),
        Some("\u{E000}")
    );
    assert_eq!(utf8_prefix_upper_bound("\u{10FFFF}"), None);
    assert_eq!(utf8_prefix_upper_bound("a\u{10FFFF}").as_deref(), Some("b"));
}

#[test]
fn kv_clear_volatile_preserves_durable_catalog_cutover_and_crash_latches() {
    let conn = mem_kv_conn();
    // Protected cutover namespace is blocked from generic kv::set/delete/delete_namespace
    // and only writable through internal cutover state machine.
    assert!(matches!(
        kv::set(
            &conn,
            &KvWrite {
                namespace: "cutover".into(),
                key: "phase".into(),
                value: "\"complete\"".into(),
                durability: KvDurability::Volatile,
                expires_at_ms: None,
                updated_at_ms: 10,
            }
        ),
        Err(CacheError::InvalidInput(_))
    ));
    assert!(matches!(
        kv::delete(&conn, "cutover", "phase"),
        Err(CacheError::InvalidInput(_))
    ));
    assert!(matches!(
        kv::delete_namespace(&conn, "cutover"),
        Err(CacheError::InvalidInput(_))
    ));
    kv::ops::set_internal(
        &conn,
        &KvWrite {
            namespace: "cutover".into(),
            key: "phase".into(),
            value: "\"complete\"".into(),
            durability: KvDurability::Volatile,
            expires_at_ms: None,
            updated_at_ms: 10,
        },
    )
    .expect("internal cutover write");

    let writes = vec![
        // Volatile cache entries (MUST be cleared).
        KvWrite {
            namespace: "volatile_cache".into(),
            key: "hot:1".into(),
            value: "ephemeral".into(),
            durability: KvDurability::Volatile,
            expires_at_ms: None,
            updated_at_ms: 10,
        },
        // Explicit durable entry in arbitrary namespace (MUST survive).
        KvWrite {
            namespace: "volatile_cache".into(),
            key: "pinned:meta".into(),
            value: "keep".into(),
            durability: KvDurability::Durable,
            expires_at_ms: None,
            updated_at_ms: 10,
        },
        // Protected catalog metadata key even if caller mistakenly passes Volatile (MUST survive).
        KvWrite {
            namespace: "legacy_kv".into(),
            key: "goat.catalog.metadata.v2".into(),
            value: "{\"schemaVersion\":2}".into(),
            durability: KvDurability::Volatile,
            expires_at_ms: None,
            updated_at_ms: 10,
        },
        // Protected crash_latch namespace even if caller passes Volatile (MUST survive).
        KvWrite {
            namespace: "crash_latch".into(),
            key: "boot_count".into(),
            value: "2".into(),
            durability: KvDurability::Volatile,
            expires_at_ms: None,
            updated_at_ms: 10,
        },
    ];
    kv::set_batch(&conn, &writes).expect("seed");

    let cleared = kv::clear_volatile(&conn).expect("clear_volatile");
    assert_eq!(cleared, 1);

    assert!(
        kv::get(&conn, "volatile_cache", "hot:1", 20)
            .expect("get")
            .is_none()
    );
    assert!(
        kv::get(&conn, "volatile_cache", "pinned:meta", 20)
            .expect("get")
            .is_some()
    );
    assert!(
        kv::get(&conn, "legacy_kv", "goat.catalog.metadata.v2", 20)
            .expect("get")
            .is_some()
    );
    assert!(
        kv::get(&conn, "cutover", "phase", 20)
            .expect("get")
            .is_some()
    );
    assert!(
        kv::get(&conn, "crash_latch", "boot_count", 20)
            .expect("get")
            .is_some()
    );
}

#[test]
fn kv_octet_length_counts_utf8_bytes_accurately_for_multibyte_text() {
    let conn = mem_kv_conn();
    let ns = "utf8";
    let key = "키"; // 3 bytes
    let val = "안녕🚀"; // 6 + 4 = 10 bytes
    kv::set(
        &conn,
        &KvWrite {
            namespace: ns.into(),
            key: key.into(),
            value: val.into(),
            durability: KvDurability::Durable,
            expires_at_ms: None,
            updated_at_ms: 1,
        },
    )
    .expect("set durable");
    kv::set(
        &conn,
        &KvWrite {
            namespace: ns.into(),
            key: "v".into(),
            value: "abcd".into(),
            durability: KvDurability::Volatile,
            expires_at_ms: Some(100),
            updated_at_ms: 1,
        },
    )
    .expect("set volatile");

    let expected_durable = (ns.len() + key.len() + val.len()) as u64;
    let expected_volatile = (ns.len() + 1 + 4) as u64;
    let st = kv::stats(&conn, Some(ns), 50).expect("stats");
    assert_eq!(st.durable_entries, 1);
    assert_eq!(st.volatile_entries, 1);
    assert_eq!(st.durable_bytes, expected_durable);
    assert_eq!(st.volatile_bytes, expected_volatile);
    assert_eq!(st.total_bytes, expected_durable + expected_volatile);
    assert_eq!(
        kv::namespace_bytes_octet_length(&conn, ns, 50).expect("ns bytes"),
        expected_durable + expected_volatile
    );
    // After expiry at now=100, volatile entry no longer counts.
    assert_eq!(
        kv::total_bytes_octet_length(&conn, 100).expect("total bytes"),
        expected_durable
    );

    // Input validation checks.
    assert!(matches!(
        kv::get(&conn, "", "k", 0),
        Err(CacheError::InvalidInput(_))
    ));
    let oversized: Vec<String> = (0..=MAX_KV_BATCH_OPS).map(|i| format!("k{i}")).collect();
    assert!(matches!(
        kv::get_batch(&conn, "ns", &oversized, 0),
        Err(CacheError::InvalidInput(_))
    ));
}

#[test]
fn sibling_db_engine_enforces_50_suspension_cycles_and_wal_pragmas() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join(SHELL_STORE_FILENAME);
    let engine =
        SiblingDbEngine::open_lazy(&db_path, 1, CacheConfig::default(), Arc::new(KvOnlySchema));
    assert_eq!(engine.open_connection_count(), 0);

    for cycle in 1u64..=50 {
        let key = format!("cycle-{cycle}");
        engine
            .write(cycle, WriteClass::Optional, move |c| {
                kv::set(
                    c,
                    &KvWrite {
                        namespace: "cycles".into(),
                        key,
                        value: format!("v{cycle}"),
                        durability: KvDurability::Durable,
                        expires_at_ms: None,
                        updated_at_ms: cycle as i64,
                    },
                )
            })
            .expect("write");

        // Verify WAL safety pragmas on first cycle.
        if cycle == 1 {
            engine
                .read(cycle, ReadClass::Required, |c| {
                    let journal: String = c.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
                    let locking: String = c.query_row("PRAGMA locking_mode", [], |r| r.get(0))?;
                    let mmap: i64 = c.query_row("PRAGMA mmap_size", [], |r| r.get(0))?;
                    let cache_size: i64 = c.query_row("PRAGMA cache_size", [], |r| r.get(0))?;
                    let journal_limit: i64 =
                        c.query_row("PRAGMA journal_size_limit", [], |r| r.get(0))?;
                    let query_only: i64 = c.query_row("PRAGMA query_only", [], |r| r.get(0))?;
                    let no_ckpt = c.db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE)?;
                    assert_eq!(journal.to_ascii_lowercase(), "wal");
                    assert_eq!(locking.to_ascii_lowercase(), "normal");
                    assert_eq!(mmap, 0);
                    assert_eq!(cache_size, -crate::connection::PAGE_CACHE_KIB);
                    assert_eq!(
                        journal_limit,
                        CacheConfig::default().journal_size_limit_bytes
                    );
                    assert_eq!(query_only, 1);
                    assert!(no_ckpt);
                    Ok(())
                })
                .expect("pragma check");
        }

        // pause_writes refuses Optional/Speculative but admits Essential/Required.
        assert_eq!(engine.pause_writes(cycle), LifecycleOutcome::Applied);
        assert!(matches!(
            engine.read(cycle, ReadClass::Speculative, |c| {
                kv::get(c, "cycles", "cycle-1", 100)
            }),
            Err(CacheError::Paused)
        ));
        assert!(
            engine
                .read(cycle, ReadClass::Required, |c| {
                    kv::get(c, "cycles", &format!("cycle-{cycle}"), 100)
                })
                .expect("required read while paused")
                .is_some()
        );

        let report = engine.quiesce_and_close(cycle, 200);
        assert_eq!(report.outcome, QuiesceOutcome::Closed);
        assert_eq!(report.open_connections_after, 0);
        assert_eq!(report.active_transactions_after, 0);
        assert_eq!(engine.open_connection_count(), 0);
        assert_eq!(engine.phase(), Phase::Quiescent);

        // Suspended store refuses reads/writes and trim_memory does not reopen it.
        assert!(matches!(
            engine.read(cycle, ReadClass::Required, |_| Ok(())),
            Err(CacheError::Suspended)
        ));
        assert_eq!(engine.trim_memory().expect("trim while quiescent"), 0);
        assert_eq!(engine.open_connection_count(), 0);

        // Resume advances generation without eagerly opening connections.
        assert_eq!(engine.resume_writes(cycle + 1), LifecycleOutcome::Applied);
        assert_eq!(engine.phase(), Phase::Resuming);
        assert_eq!(engine.open_connection_count(), 0);

        // Stale generation is refused.
        assert!(matches!(
            engine.read(cycle, ReadClass::Required, |_| Ok(())),
            Err(CacheError::StaleGeneration { .. })
        ));
    }

    // Next foreground read lazily reopens and observes all 50 persisted entries.
    let all = engine
        .read(51, ReadClass::Required, |c| {
            kv::prefix_scan(c, "cycles", "cycle-", Some(100), 1000)
        })
        .expect("lazy reopen read");
    assert_eq!(all.len(), 50);
    assert!(engine.open_connection_count() >= 2);
    assert!(engine.trim_memory().expect("trim drops idle readers") >= 1);
}

#[test]
fn kv_batch_aggregate_byte_cap_and_durable_sync_full_mode_are_enforced() {
    let conn = mem_kv_conn();
    let big_val = "x".repeat(3 * 1024 * 1024);
    let oversized_batch = vec![
        KvWrite {
            namespace: "bulk".into(),
            key: "k1".into(),
            value: big_val.clone(),
            durability: KvDurability::Volatile,
            expires_at_ms: None,
            updated_at_ms: 1,
        },
        KvWrite {
            namespace: "bulk".into(),
            key: "k2".into(),
            value: big_val.clone(),
            durability: KvDurability::Volatile,
            expires_at_ms: None,
            updated_at_ms: 1,
        },
        KvWrite {
            namespace: "bulk".into(),
            key: "k3".into(),
            value: big_val,
            durability: KvDurability::Volatile,
            expires_at_ms: None,
            updated_at_ms: 1,
        },
    ];
    assert!(matches!(
        kv::set_batch(&conn, &oversized_batch),
        Err(CacheError::InvalidInput(_))
    ));

    // Individual sets within MAX_KV_VALUE_BYTES succeed, but reading them together via get_batch
    // or prefix_scan enforces MAX_KV_BATCH_TOTAL_BYTES (8 MiB).
    for item in &oversized_batch {
        kv::set(&conn, item).expect("individual set");
    }
    assert!(matches!(
        kv::get_batch(&conn, "bulk", &["k1".into(), "k2".into(), "k3".into()], 10),
        Err(CacheError::InvalidInput(_))
    ));
    assert!(matches!(
        kv::prefix_scan(&conn, "bulk", "k", Some(10), 10),
        Err(CacheError::InvalidInput(_))
    ));

    // Verify write_durable runs under PRAGMA synchronous = FULL (2) and restores NORMAL (1).
    let dir = tempfile::tempdir().expect("tempdir");
    let engine = SiblingDbEngine::open(
        dir.path().join(SHELL_STORE_FILENAME),
        1,
        CacheConfig::default(),
        Arc::new(KvOnlySchema),
    )
    .expect("open");
    let sync_during_durable: i64 = engine
        .write_durable(1, WriteClass::Essential, |c| {
            let level: i64 = c.query_row("PRAGMA synchronous", [], |r| r.get(0))?;
            Ok(level)
        })
        .expect("durable write");
    assert_eq!(
        sync_during_durable, 2,
        "expected PRAGMA synchronous = FULL (2)"
    );
    let sync_after: i64 = engine
        .write(1, WriteClass::Essential, |c| {
            let level: i64 = c.query_row("PRAGMA synchronous", [], |r| r.get(0))?;
            Ok(level)
        })
        .expect("normal write");
    assert_eq!(
        sync_after, 1,
        "expected PRAGMA synchronous restored to NORMAL (1)"
    );
}

#[test]
fn external_readonly_connections_are_counted_and_awaited_by_quiesce() {
    let dir = tempfile::tempdir().expect("tempdir");
    let ext_db = dir.path().join("legacy.db");
    {
        let c = Connection::open(&ext_db).expect("create legacy");
        c.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY); INSERT INTO t VALUES (1);")
            .expect("seed");
    }
    let engine = Arc::new(
        SiblingDbEngine::open(
            dir.path().join(SHELL_STORE_FILENAME),
            1,
            CacheConfig::default(),
            Arc::new(KvOnlySchema),
        )
        .expect("open"),
    );
    let baseline_open = engine.open_connection_count();
    let guard = engine.begin_external_read(1).expect("admit external");
    let ext_conn = guard.open_readonly_sqlite(&ext_db).expect("open tracked");
    assert_eq!(engine.open_connection_count(), baseline_open + 1);

    let started_quiesce = Arc::new(std::sync::Barrier::new(2));
    let eng_q = Arc::clone(&engine);
    let bar_q = Arc::clone(&started_quiesce);
    let quiescer = std::thread::spawn(move || {
        bar_q.wait();
        eng_q.quiesce_and_close(1, 0)
    });
    started_quiesce.wait();
    // Wait until quiesce signals cancellation to our external guard (no sleep).
    while guard.check_cancelled().is_ok() {
        std::thread::yield_now();
    }
    drop(ext_conn);
    drop(guard);

    let report = quiescer.join().expect("join quiesce");
    assert_eq!(report.outcome, QuiesceOutcome::Closed);
    assert_eq!(report.open_connections_after, 0);
    assert_eq!(engine.open_connection_count(), 0);
}

#[test]
fn trim_memory_returns_freed_pages_to_the_file_system_and_keeps_durable_rows() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join(SHELL_STORE_FILENAME);
    let engine = SiblingDbEngine::open(&path, 1, CacheConfig::default(), Arc::new(KvOnlySchema))
        .expect("open");
    let durable = ["note_outbox", "composer_drafts", "catalog"];
    engine
        .write(1, WriteClass::Essential, move |c| {
            let row = |namespace: &str, key: String, value: String, durability| KvWrite {
                namespace: namespace.into(),
                key,
                value,
                durability,
                expires_at_ms: None,
                updated_at_ms: 1,
            };
            for i in 0..64 {
                let value = "x".repeat(64 * 1024);
                kv::set(
                    c,
                    &row("artifacts", format!("a{i}"), value, KvDurability::Volatile),
                )?;
            }
            for namespace in durable {
                let value = format!("{namespace}-value");
                kv::set(c, &row(namespace, "k".into(), value, KvDurability::Durable))?;
            }
            Ok(())
        })
        .expect("seed");
    engine.trim_memory().expect("checkpoint the seeded rows");
    let full = std::fs::metadata(&path).expect("stat").len();
    assert!(full > 4 * 1024 * 1024, "seeded file is {full} bytes");

    engine
        .write(1, WriteClass::Essential, |c| {
            kv::delete_namespace(c, "artifacts")
        })
        .expect("delete");
    engine.trim_memory().expect("trim");

    let trimmed = std::fs::metadata(&path).expect("stat").len();
    assert!(
        trimmed < full / 10,
        "deleted pages must leave the file: {full} -> {trimmed} bytes"
    );
    let free: i64 = engine
        .read(1, ReadClass::Required, |c| {
            Ok(c.query_row("PRAGMA freelist_count", [], |row| row.get(0))?)
        })
        .expect("freelist");
    assert_eq!(free, 0);
    for namespace in durable {
        let kept = engine
            .read(1, ReadClass::Required, |c| kv::get(c, namespace, "k", 2))
            .expect("read")
            .expect("durable row survives the vacuum");
        assert_eq!(kept.value, format!("{namespace}-value"));
    }
}
