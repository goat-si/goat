use goat2_client_cache::fts::FtsHit;
use goat2_client_cache::kv::KvEntry;
use goat2_client_cache::legacy_import::{CleanupManifest, MigrationPhase, MigrationReport};
use goat2_client_cache::shell_cards::{ShellCardQuery, ShellCardRecord};
use goat2_client_cache::{
    CONVERSATION_SCHEMA_VERSION, CacheConfig, CacheError, ClientCache, MAX_SIBLING_SCHEMA_VERSION,
    QuiesceOutcome, SHELL_STORE_FILENAME, SchemaHook, SiblingStoreLayout,
    configure_sibling_wal_connection, ensure_sibling_schema,
};
use rusqlite::config::DbConfig;
use rusqlite::{Connection, OpenFlags};

struct TestShellSchema {
    version: i64,
}

impl SchemaHook for TestShellSchema {
    fn schema_version(&self) -> i64 {
        self.version
    }

    fn apply_schema(&self, conn: &Connection) -> Result<(), CacheError> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS test_kv (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL);",
        )?;
        Ok(())
    }
}

#[test]
fn sibling_store_layout_derives_sibling_path_and_rejects_invalid_paths() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conv = dir.path().join("conversations.sqlite");
    let layout = SiblingStoreLayout::from_conversations_path(&conv).expect("valid layout");
    assert_eq!(layout.conversations_path(), conv.as_path());
    assert_eq!(
        layout.shell_store_path(),
        dir.path().join(SHELL_STORE_FILENAME)
    );

    // Reject empty, root, trailing-separator directory, and dot-component paths.
    for invalid in [
        "",
        "/",
        "/tmp/dir/",
        "/tmp/conversations.sqlite/",
        "dir\\conversations.sqlite\\",
        ".",
        "..",
        "/tmp/dir/.",
        "/tmp/dir/..",
    ] {
        assert!(
            matches!(
                SiblingStoreLayout::from_conversations_path(invalid),
                Err(CacheError::InvalidInput(_))
            ),
            "expected invalid path rejection for {invalid:?}"
        );
    }
    // Reject aliasing conversations.sqlite onto shell-store.sqlite (including case variants for APFS/NTFS).
    for alias in [
        SHELL_STORE_FILENAME,
        "SHELL-STORE.SQLITE",
        "Shell-Store.sqlite",
    ] {
        assert!(
            matches!(
                SiblingStoreLayout::from_conversations_path(dir.path().join(alias)),
                Err(CacheError::InvalidInput(_))
            ),
            "expected alias rejection for {alias:?}"
        );
    }
}

#[test]
fn sibling_wal_configuration_enforces_ios_suspension_safety_pragmas() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join(SHELL_STORE_FILENAME);
    let config = CacheConfig::default();

    let writer = Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .expect("open writer");
    configure_sibling_wal_connection(&writer, false, &config).expect("configure writer");

    let journal: String = writer
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .expect("journal_mode");
    assert_eq!(journal.to_ascii_lowercase(), "wal");
    let locking: String = writer
        .query_row("PRAGMA locking_mode", [], |row| row.get(0))
        .expect("locking_mode");
    assert_eq!(locking.to_ascii_lowercase(), "normal");
    let mmap: i64 = writer
        .query_row("PRAGMA mmap_size", [], |row| row.get(0))
        .expect("mmap_size");
    assert_eq!(mmap, 0);
    let autockpt: i64 = writer
        .query_row("PRAGMA wal_autocheckpoint", [], |row| row.get(0))
        .expect("wal_autocheckpoint");
    assert_eq!(autockpt, 0);
    assert!(
        writer
            .db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE)
            .expect("db_config")
    );

    let reader = Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .expect("open reader");
    configure_sibling_wal_connection(&reader, true, &config).expect("configure reader");
    let query_only: i64 = reader
        .query_row("PRAGMA query_only", [], |row| row.get(0))
        .expect("query_only");
    assert_eq!(query_only, 1);
}

#[test]
fn ensure_sibling_schema_handles_fresh_reopen_and_unsupported_versions() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join(SHELL_STORE_FILENAME);
    let conn = Connection::open(&db_path).expect("open");

    // Non-positive and > i32::MAX schema versions are rejected (SQLite user_version is signed 32-bit).
    for invalid_version in [-1_i64, 0, MAX_SIBLING_SCHEMA_VERSION + 1] {
        assert!(
            matches!(
                ensure_sibling_schema(
                    &conn,
                    &TestShellSchema {
                        version: invalid_version
                    }
                ),
                Err(CacheError::InvalidInput(_))
            ),
            "expected invalid version rejection for {invalid_version}"
        );
    }
    let version_after_reject: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("user_version");
    assert_eq!(version_after_reject, 0);

    // Fresh DB initializes to v1.
    assert_eq!(
        ensure_sibling_schema(&conn, &TestShellSchema { version: 1 }).expect("init v1"),
        1
    );
    // Idempotent reopen succeeds.
    assert_eq!(
        ensure_sibling_schema(&conn, &TestShellSchema { version: 1 }).expect("reopen v1"),
        1
    );
    // Mismatched version fails closed with UnsupportedSchema.
    assert!(matches!(
        ensure_sibling_schema(&conn, &TestShellSchema { version: 2 }),
        Err(CacheError::UnsupportedSchema(1))
    ));
}

#[test]
fn sibling_store_keeps_conversations_db_pinned_to_v1_while_conversation_cache_quiesces() {
    let dir = tempfile::tempdir().expect("tempdir");
    let layout =
        SiblingStoreLayout::from_conversations_path(dir.path().join("conversations.sqlite"))
            .expect("layout");

    let cache = ClientCache::open(layout.conversations_path(), 1, CacheConfig::default())
        .expect("open conversations cache");
    let sibling = Connection::open(layout.shell_store_path()).expect("open sibling");
    configure_sibling_wal_connection(&sibling, false, &CacheConfig::default())
        .expect("configure sibling");
    ensure_sibling_schema(&sibling, &TestShellSchema { version: 2 }).expect("init sibling v2");

    // Conversation cache quiesces independently while sibling store is open; M1-C wires the
    // sibling store's own suspension lifecycle into NativeSuspension so both close to 0 handles.
    let report = cache.quiesce_and_close(1, 200);
    assert_eq!(report.outcome, QuiesceOutcome::Closed);
    assert_eq!(cache.open_connection_count(), 0);
    drop(sibling);

    // Verify conversations.sqlite matches the expected schema version (v4: CJK bigram index + root/priority/launcher counts).
    let conv_conn = Connection::open(layout.conversations_path()).expect("reopen conversations");
    let conv_version: i64 = conv_conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("user_version");
    assert_eq!(conv_version, CONVERSATION_SCHEMA_VERSION);
    assert_eq!(conv_version, 4);

    // Verify M1-C contract records serialize cleanly.
    let kv = KvEntry {
        namespace: "cutover".into(),
        key: "phase".into(),
        value: "\"complete\"".into(),
        updated_at_ms: 100,
    };
    assert_eq!(
        serde_json::from_str::<KvEntry>(&serde_json::to_string(&kv).unwrap()).unwrap(),
        kv
    );
    let card = ShellCardRecord {
        environment_id: "env-1".into(),
        thread_id: "thr-1".into(),
        kind: "thread".into(),
        title: "Title".into(),
        subtitle: "Sub".into(),
        sort_ts_ms: 200,
        json_blob: "{}".into(),
    };
    assert_eq!(
        serde_json::from_str::<ShellCardRecord>(&serde_json::to_string(&card).unwrap()).unwrap(),
        card
    );
    let report_contract = MigrationReport {
        phase: Some(MigrationPhase::ImportedPendingCleanup),
        imported_kv_entries: 3,
        imported_shell_cards: 1,
        imported_outbox_entries: 2,
        imported_drafts: 1,
        cleanup_manifest: CleanupManifest {
            legacy_file_paths: vec!["Documents/thread-outbox/1.json".into()],
            note_outbox_keys: vec!["note-1".into()],
            app_group_keys: vec!["share-1".into()],
        },
    };
    assert_eq!(
        serde_json::from_str::<MigrationReport>(&serde_json::to_string(&report_contract).unwrap())
            .unwrap(),
        report_contract
    );
    let _ = (
        ShellCardQuery::default(),
        FtsHit {
            environment_id: "env-1".into(),
            thread_id: "thr-1".into(),
            kind: "thread".into(),
            title: "Title".into(),
            subtitle: "Sub".into(),
            sort_ts_ms: 200,
        },
    );
}
