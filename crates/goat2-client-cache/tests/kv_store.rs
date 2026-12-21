use std::path::Path;

use goat2_client_cache::{
    CacheConfig, CacheError, CacheWrite, ClientCache, MAX_KV_KEY_BYTES, MAX_KV_VALUE_BYTES,
    ReadClass, ShellCardRecord, WriteClass,
};

fn wal_bytes(db: &Path) -> u64 {
    let mut os = db.as_os_str().to_os_string();
    os.push("-wal");
    std::fs::metadata(os).map(|m| m.len()).unwrap_or(0)
}

fn sample_card(machine_idx: usize, card_idx: usize) -> ShellCardRecord {
    let machine_id = format!("machine-{machine_idx:03}");
    let thread_id = format!("thr-{card_idx:05}");
    let project_id = format!("proj-{:02}", card_idx % 10);
    let archived = (card_idx / 100) % 20 == 19;
    let needs_you = (card_idx / 100).is_multiple_of(20);
    let running = !archived && card_idx.is_multiple_of(7);
    let title = format!("Build task #{card_idx} on {machine_id}");
    ShellCardRecord {
        machine_id,
        thread_id,
        project_id,
        parent_thread_id: None,
        title,
        status: if running {
            "running".into()
        } else if needs_you {
            "waiting".into()
        } else {
            "idle".into()
        },
        running,
        needs_you,
        archived,
        updated_at_ms: 1_700_000_000_000 + (card_idx as i64) * 1_000,
        card_seq: card_idx as u64 + 1,
        payload: format!(r#"{{"seq":{card_idx}}}"#).into_bytes(),
        launcher_key: None,
        is_root: true,
        priority_flags: 0,
    }
}

#[test]
fn schema_v1_migrates_cleanly_to_v2_preserving_scopes_and_deltas() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("cache.sqlite");

    // Create a genuine v1 database with scopes and deltas.
    {
        let conn = rusqlite::Connection::open(&db).expect("raw open");
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE scopes (
                 scope TEXT PRIMARY KEY NOT NULL,
                 baseline_seq INTEGER NOT NULL,
                 baseline BLOB NOT NULL,
                 cursor_seq INTEGER NOT NULL,
                 generation INTEGER NOT NULL
             );
             CREATE TABLE deltas (
                 scope TEXT NOT NULL,
                 seq INTEGER NOT NULL,
                 payload BLOB NOT NULL,
                 generation INTEGER NOT NULL,
                 PRIMARY KEY (scope, seq)
             ) WITHOUT ROWID;
             INSERT INTO scopes (scope, baseline_seq, baseline, cursor_seq, generation)
             VALUES ('s1', 5, X'616263', 6, 1);
             INSERT INTO deltas (scope, seq, payload, generation)
             VALUES ('s1', 6, X'6465', 1);
             PRAGMA user_version = 1;",
        )
        .expect("seed v1");
    }

    let cache = ClientCache::open(&db, 1, CacheConfig::default()).expect("open & migrate");
    let snap = cache
        .load_scope(1, ReadClass::Required, "s1")
        .expect("load scope")
        .value
        .expect("scope exists");
    assert_eq!(snap.baseline, b"abc");
    assert_eq!(snap.cursor_seq, 6);
    assert_eq!(snap.deltas.len(), 1);
    assert_eq!(snap.deltas[0].payload, b"de");

    // New kv_entries and shell_cards tables work immediately after migration.
    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::PutKv {
                key: "boot:route".into(),
                value: b"Home".to_vec(),
                version: 1,
                updated_at_ms: 100,
                expires_at_ms: None,
            },
        )
        .expect("put kv");
    let kv = cache
        .get_kv(1, ReadClass::Required, "boot:route", Some(100))
        .expect("get kv")
        .value
        .expect("kv present");
    assert_eq!(kv.value, b"Home");

    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::UpsertShellCards {
                cards: vec![sample_card(0, 0)],
            },
        )
        .expect("upsert card");
    let summary = cache
        .shell_summary(1, ReadClass::Required)
        .expect("summary")
        .value;
    assert_eq!(summary.total_cards, 1);
    assert!(cache.verify_consistency(1).expect("verify").is_empty());

    // Unsupported future schema version is still rejected.
    let bad_db = dir.path().join("future.sqlite");
    {
        let conn = rusqlite::Connection::open(&bad_db).expect("open bad");
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA user_version = 99;")
            .expect("seed future");
    }
    let err = ClientCache::open(&bad_db, 1, CacheConfig::default())
        .err()
        .expect("future version must fail");
    assert!(matches!(err, CacheError::UnsupportedSchema(99)), "{err:?}");
}

#[test]
fn kv_entries_roundtrip_versioning_ttl_and_bounds() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("cache.sqlite");
    let cache = ClientCache::open(&db, 1, CacheConfig::default()).expect("open");

    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::Batch(vec![
                CacheWrite::PutKv {
                    key: "shell:cursor:m1".into(),
                    value: b"seq-10".to_vec(),
                    version: 1,
                    updated_at_ms: 1_000,
                    expires_at_ms: None,
                },
                CacheWrite::PutKv {
                    key: "shell:ephemeral".into(),
                    value: b"temp".to_vec(),
                    version: 1,
                    updated_at_ms: 1_000,
                    expires_at_ms: Some(2_000),
                },
            ]),
        )
        .expect("put batch");

    // Rewriting identical KV entry adds 0 WAL frames.
    let wal_before = wal_bytes(&db);
    cache
        .write(
            1,
            WriteClass::Optional,
            CacheWrite::PutKv {
                key: "shell:cursor:m1".into(),
                value: b"seq-10".to_vec(),
                version: 1,
                updated_at_ms: 1_000,
                expires_at_ms: None,
            },
        )
        .expect("idempotent put");
    assert_eq!(
        wal_bytes(&db),
        wal_before,
        "identical KV rewrite must add 0 WAL bytes"
    );

    // Before expiry: visible. At/after expiry: invisible.
    assert!(
        cache
            .get_kv(1, ReadClass::Required, "shell:ephemeral", Some(1_999))
            .expect("get before expiry")
            .value
            .is_some()
    );
    assert!(
        cache
            .get_kv(1, ReadClass::Required, "shell:ephemeral", Some(2_000))
            .expect("get at expiry")
            .value
            .is_none()
    );

    let prefixed = cache
        .list_kv_prefix(1, ReadClass::Required, "shell:", None, Some(2_000), 10)
        .expect("prefix")
        .value;
    assert_eq!(prefixed.len(), 1);
    assert_eq!(prefixed[0].key, "shell:cursor:m1");

    // Pagination via after_key and prefix/all clearing.
    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::Batch(vec![
                CacheWrite::PutKv {
                    key: "page:a".into(),
                    value: b"1".to_vec(),
                    version: 1,
                    updated_at_ms: 1_000,
                    expires_at_ms: None,
                },
                CacheWrite::PutKv {
                    key: "page:b".into(),
                    value: b"2".to_vec(),
                    version: 1,
                    updated_at_ms: 1_000,
                    expires_at_ms: None,
                },
                CacheWrite::PutKv {
                    key: "page:c".into(),
                    value: b"3".to_vec(),
                    version: 1,
                    updated_at_ms: 1_000,
                    expires_at_ms: None,
                },
            ]),
        )
        .expect("put paged kv");
    let page1 = cache
        .list_kv_prefix(1, ReadClass::Required, "page:", None, None, 2)
        .expect("page1")
        .value;
    assert_eq!(page1.len(), 2);
    assert_eq!(page1[0].key, "page:a");
    assert_eq!(page1[1].key, "page:b");
    let page2 = cache
        .list_kv_prefix(1, ReadClass::Required, "page:", Some("page:b"), None, 2)
        .expect("page2")
        .value;
    assert_eq!(page2.len(), 1);
    assert_eq!(page2[0].key, "page:c");
    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::ClearKvPrefix {
                prefix: "page:".into(),
            },
        )
        .expect("clear prefix");
    assert!(
        cache
            .list_kv_prefix(1, ReadClass::Required, "page:", None, None, 10)
            .expect("after clear prefix")
            .value
            .is_empty()
    );
    // Unrelated prefix remains intact until ClearAllKv.
    assert!(
        cache
            .get_kv(1, ReadClass::Required, "shell:cursor:m1", None)
            .expect("other key intact")
            .value
            .is_some()
    );
    cache
        .write(1, WriteClass::Essential, CacheWrite::ClearAllKv)
        .expect("clear all kv");
    assert!(
        cache
            .get_kv(1, ReadClass::Required, "shell:cursor:m1", None)
            .expect("after clear all")
            .value
            .is_none()
    );

    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::PruneExpiredKv { now_ms: 2_000 },
        )
        .expect("prune expired");
    assert!(
        cache
            .get_kv(1, ReadClass::Required, "shell:ephemeral", None)
            .expect("get pruned")
            .value
            .is_none()
    );

    // Negative bounds checks.
    assert!(matches!(
        cache.write(
            1,
            WriteClass::Essential,
            CacheWrite::PutKv {
                key: String::new(),
                value: b"x".to_vec(),
                version: 1,
                updated_at_ms: 1,
                expires_at_ms: None,
            },
        ),
        Err(CacheError::InvalidInput(_))
    ));
    assert!(matches!(
        cache.write(
            1,
            WriteClass::Essential,
            CacheWrite::PutKv {
                key: "k".repeat(MAX_KV_KEY_BYTES + 1),
                value: b"x".to_vec(),
                version: 1,
                updated_at_ms: 1,
                expires_at_ms: None,
            },
        ),
        Err(CacheError::InvalidInput(_))
    ));
    assert!(matches!(
        cache.write(
            1,
            WriteClass::Essential,
            CacheWrite::PutKv {
                key: "k".into(),
                value: vec![0u8; MAX_KV_VALUE_BYTES + 1],
                version: 1,
                updated_at_ms: 1,
                expires_at_ms: None,
            },
        ),
        Err(CacheError::InvalidInput(_))
    ));
}
