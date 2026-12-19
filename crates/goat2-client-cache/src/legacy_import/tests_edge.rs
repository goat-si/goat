use std::fs;
use std::path::Path;

use rusqlite::Connection;

use crate::error::CacheError;
use crate::legacy_import::{
    AppGroupEntry, CUTOVER_NAMESPACE, CUTOVER_PHASE_KEY, LegacyImportSources, MigrationPhase,
    SiblingShellStore,
};
use crate::sibling_store::SHELL_STORE_FILENAME;
use crate::{CacheConfig, ReadClass};

fn valid_note(env: &str, path: &str, body: &str, ts: i64) -> String {
    serde_json::json!({
        "environmentId": env,
        "path": path,
        "body": body,
        "baseRevision": null,
        "localUpdatedAt": ts,
        "state": "pending",
        "current": null,
        "inFlight": null
    })
    .to_string()
}

fn create_note_db(path: &Path, rows: &[(&str, &str, String, i64)]) {
    let conn = Connection::open(path).expect("open note db");
    conn.execute_batch(
        "CREATE TABLE note_outbox (
            environment_id TEXT NOT NULL,
            path TEXT NOT NULL,
            payload TEXT NOT NULL,
            updated_at INTEGER NOT NULL,
            PRIMARY KEY (environment_id, path)
        ) WITHOUT ROWID;",
    )
    .expect("schema");
    for (env, note_path, payload, ts) in rows {
        conn.execute(
            "INSERT INTO note_outbox VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![env, note_path, payload, ts],
        )
        .expect("insert note");
    }
}

#[test]
fn composite_note_identities_never_collide_and_duplicate_app_group_keys_fail_closed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let client_db = dir.path().join("client.db");
    create_note_db(
        &client_db,
        &[
            (
                "env",
                "project:draft.md",
                valid_note("env", "project:draft.md", "first", 10),
                10,
            ),
            (
                "env:project",
                "draft.md",
                valid_note("env:project", "draft.md", "second", 20),
                20,
            ),
        ],
    );

    let store = SiblingShellStore::open(
        dir.path().join(SHELL_STORE_FILENAME),
        1,
        CacheConfig::default(),
    )
    .expect("open");

    // Duplicate app_group keys fail closed before authorizing cleanup.
    assert!(matches!(
        store.legacy_import_run(
            1,
            &LegacyImportSources {
                app_group_entries: vec![
                    AppGroupEntry {
                        key: "dup".into(),
                        value: "a".into(),
                    },
                    AppGroupEntry {
                        key: "dup".into(),
                        value: "b".into(),
                    },
                ],
                ..LegacyImportSources::default()
            },
            100,
        ),
        Err(CacheError::InvalidInput(_))
    ));

    let rep = store
        .legacy_import_run(
            1,
            &LegacyImportSources {
                client_db_path: Some(client_db),
                ..LegacyImportSources::default()
            },
            100,
        )
        .expect("import distinct composite notes");
    assert_eq!(rep.imported_outbox_entries, 2);
    assert_eq!(rep.cleanup_manifest.note_outbox_keys.len(), 2);
    assert_ne!(
        rep.cleanup_manifest.note_outbox_keys[0],
        rep.cleanup_manifest.note_outbox_keys[1]
    );
    let stored = store
        .kv_prefix_scan(1, ReadClass::Required, "note_outbox", "", Some(10), 200)
        .expect("scan");
    assert_eq!(stored.len(), 2);
}

#[test]
fn wrong_schema_databases_and_destination_aliases_fail_closed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let client_db = dir.path().join("client.db");
    create_note_db(
        &client_db,
        &[("env-1", "a.md", valid_note("env-1", "a.md", "x", 1), 1)],
    );

    let sibling_path = dir.path().join(SHELL_STORE_FILENAME);
    let store = SiblingShellStore::open(&sibling_path, 1, CacheConfig::default()).expect("open");

    // Passing client_db in hot_shell_db_path MUST fail closed (not emit empty manifest).
    assert!(matches!(
        store.legacy_import_run(
            1,
            &LegacyImportSources {
                hot_shell_db_path: Some(client_db.clone()),
                ..LegacyImportSources::default()
            },
            100,
        ),
        Err(CacheError::InvalidInput(_))
    ));

    // Passing destination shell-store.sqlite as hot_shell_db_path or client_db_path MUST fail closed.
    assert!(matches!(
        store.legacy_import_run(
            1,
            &LegacyImportSources {
                hot_shell_db_path: Some(sibling_path.clone()),
                ..LegacyImportSources::default()
            },
            100,
        ),
        Err(CacheError::InvalidInput(_))
    ));
    assert!(matches!(
        store.legacy_import_run(
            1,
            &LegacyImportSources {
                client_db_path: Some(sibling_path),
                ..LegacyImportSources::default()
            },
            100,
        ),
        Err(CacheError::InvalidInput(_))
    ));

    // Phase must still be None so a corrected retry imports the note!
    assert_eq!(
        store
            .legacy_import_status(1, ReadClass::Required, 100)
            .expect("status")
            .phase,
        None
    );
    let fixed = store
        .legacy_import_run(
            1,
            &LegacyImportSources {
                client_db_path: Some(client_db),
                ..LegacyImportSources::default()
            },
            200,
        )
        .expect("corrected retry succeeds");
    assert_eq!(fixed.imported_outbox_entries, 1);
    assert_eq!(fixed.phase, Some(MigrationPhase::ImportedPendingCleanup));
}

#[test]
fn malformed_durable_payloads_and_orphaned_reports_fail_closed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sibling_path = dir.path().join(SHELL_STORE_FILENAME);
    let store = SiblingShellStore::open(&sibling_path, 1, CacheConfig::default()).expect("open");

    // 1. Malformed note_outbox payload fails closed.
    let bad_note_db = dir.path().join("bad-note.db");
    create_note_db(&bad_note_db, &[("env-1", "a.md", "{}".into(), 1)]);
    assert!(matches!(
        store.legacy_import_run(
            1,
            &LegacyImportSources {
                client_db_path: Some(bad_note_db),
                ..LegacyImportSources::default()
            },
            100,
        ),
        Err(CacheError::InvalidInput(_))
    ));

    // 2. Thread-outbox file containing `{}` fails closed.
    let bad_outbox = dir.path().join("empty-obj-outbox");
    fs::create_dir_all(&bad_outbox).expect("mkdir");
    fs::write(bad_outbox.join("m1.json"), "{}").expect("write");
    assert!(matches!(
        store.legacy_import_run(
            1,
            &LegacyImportSources {
                thread_outbox_dir: Some(bad_outbox),
                ..LegacyImportSources::default()
            },
            100,
        ),
        Err(CacheError::InvalidInput(_))
    ));

    // 3. Snapshot with invalid composerDrafts container fails closed.
    let bad_snap_db = dir.path().join("bad-snap.db");
    {
        let c = Connection::open(&bad_snap_db).expect("open");
        c.execute_batch(
            "CREATE TABLE hot_shell_kv (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL, updated_at INTEGER NOT NULL) WITHOUT ROWID;
             INSERT INTO hot_shell_kv VALUES ('hot-shell:v1', '{\"schemaVersion\":1,\"composerDrafts\":[\"bad\"]}', 10);",
        )
        .expect("seed");
    }
    assert!(matches!(
        store.legacy_import_run(
            1,
            &LegacyImportSources {
                hot_shell_db_path: Some(bad_snap_db),
                ..LegacyImportSources::default()
            },
            100,
        ),
        Err(CacheError::InvalidInput(_))
    ));

    // 4. Orphaned cutover/report without cutover/phase fails closed on status and import.
    let ok_db = dir.path().join("ok-hot.db");
    {
        let c = Connection::open(&ok_db).expect("open");
        c.execute_batch(
            "CREATE TABLE hot_shell_kv (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL, updated_at INTEGER NOT NULL) WITHOUT ROWID;
             INSERT INTO hot_shell_kv VALUES ('goat.catalog.metadata.v2', '{}', 10);",
        )
        .expect("seed");
    }
    store
        .legacy_import_run(
            1,
            &LegacyImportSources {
                hot_shell_db_path: Some(ok_db),
                ..LegacyImportSources::default()
            },
            200,
        )
        .expect("clean import");
    {
        let raw = Connection::open(&sibling_path).expect("raw open");
        raw.execute(
            "DELETE FROM kv_entries WHERE namespace = ?1 AND key = ?2",
            rusqlite::params![CUTOVER_NAMESPACE, CUTOVER_PHASE_KEY],
        )
        .expect("delete phase only");
    }
    assert!(matches!(
        store.legacy_import_status(1, ReadClass::Required, 300),
        Err(CacheError::InvalidInput(_))
    ));
    assert!(matches!(
        store.legacy_import_run(1, &LegacyImportSources::default(), 300),
        Err(CacheError::InvalidInput(_))
    ));
}

#[cfg(unix)]
#[test]
fn symlink_legacy_db_is_rejected_while_wal_only_committed_rows_on_real_db_are_read() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().expect("tempdir");
    let real_db = dir.path().join("real-client.db");
    // Create WAL-mode DB with schema checkpointed and one committed WAL-only note!
    let writer = Connection::open(&real_db).expect("open writer");
    writer
        .execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE note_outbox (
                 environment_id TEXT NOT NULL,
                 path TEXT NOT NULL,
                 payload TEXT NOT NULL,
                 updated_at INTEGER NOT NULL,
                 PRIMARY KEY (environment_id, path)
             ) WITHOUT ROWID;
             PRAGMA wal_checkpoint(TRUNCATE);",
        )
        .expect("init wal");
    writer
        .execute(
            "INSERT INTO note_outbox VALUES ('env-1', 'wal.md', ?1, 50)",
            [valid_note("env-1", "wal.md", "in-wal", 50)],
        )
        .expect("insert wal-only row");

    let link_db = dir.path().join("link-client.db");
    symlink(&real_db, &link_db).expect("symlink");

    let store = SiblingShellStore::open(
        dir.path().join(SHELL_STORE_FILENAME),
        1,
        CacheConfig::default(),
    )
    .expect("open store");

    // Symlink DB source MUST fail closed (never silently drop WAL rows via immutable mode!).
    assert!(matches!(
        store.legacy_import_run(
            1,
            &LegacyImportSources {
                client_db_path: Some(link_db),
                ..LegacyImportSources::default()
            },
            100,
        ),
        Err(CacheError::InvalidInput(_))
    ));

    // Hard-linked DB alias MUST ALSO fail closed (ambiguous WAL sidecar identity!).
    let hard_db = dir.path().join("hard-client.db");
    fs::hard_link(&real_db, &hard_db).expect("hard_link");
    assert!(matches!(
        store.legacy_import_run(
            1,
            &LegacyImportSources {
                client_db_path: Some(hard_db.clone()),
                ..LegacyImportSources::default()
            },
            100,
        ),
        Err(CacheError::InvalidInput(_))
    ));
    fs::remove_file(&hard_db).expect("remove hard_link");

    // Real DB (single link) with active committed WAL reads the WAL-only row accurately!
    let rep = store
        .legacy_import_run(
            1,
            &LegacyImportSources {
                client_db_path: Some(real_db),
                ..LegacyImportSources::default()
            },
            100,
        )
        .expect("import real wal db");
    assert_eq!(rep.imported_outbox_entries, 1);
    drop(writer);
}

#[test]
fn unrelated_tables_and_nested_durable_payload_defects_fail_closed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = SiblingShellStore::open(
        dir.path().join(SHELL_STORE_FILENAME),
        1,
        CacheConfig::default(),
    )
    .expect("open");

    // 1. Unrelated DB with bogus client_cache(unrelated TEXT) + documents MUST fail closed.
    let bogus_db = dir.path().join("bogus.db");
    {
        let c = Connection::open(&bogus_db).expect("open");
        c.execute_batch(
            "CREATE TABLE client_cache (unrelated TEXT);
             CREATE TABLE documents (id INTEGER PRIMARY KEY);",
        )
        .expect("seed");
    }
    assert!(matches!(
        store.legacy_import_run(
            1,
            &LegacyImportSources {
                client_db_path: Some(bogus_db),
                ..LegacyImportSources::default()
            },
            100,
        ),
        Err(CacheError::InvalidInput(_))
    ));

    // 2. Note with mismatched payload environmentId vs SQLite row fails closed.
    let mismatch_db = dir.path().join("mismatch.db");
    create_note_db(
        &mismatch_db,
        &[("env-1", "a.md", valid_note("env-OTHER", "a.md", "hi", 1), 1)],
    );
    assert!(matches!(
        store.legacy_import_run(
            1,
            &LegacyImportSources {
                client_db_path: Some(mismatch_db),
                ..LegacyImportSources::default()
            },
            100,
        ),
        Err(CacheError::InvalidInput(_))
    ));

    // 3. Note with numeric baseRevision and empty inFlight object fails closed.
    let bad_nested_db = dir.path().join("bad-nested.db");
    create_note_db(
        &bad_nested_db,
        &[(
            "env-1",
            "a.md",
            serde_json::json!({
                "environmentId": "env-1",
                "path": "a.md",
                "body": "hi",
                "baseRevision": 123,
                "localUpdatedAt": 1,
                "state": "pending",
                "current": null,
                "inFlight": {}
            })
            .to_string(),
            1,
        )],
    );
    assert!(matches!(
        store.legacy_import_run(
            1,
            &LegacyImportSources {
                client_db_path: Some(bad_nested_db),
                ..LegacyImportSources::default()
            },
            100,
        ),
        Err(CacheError::InvalidInput(_))
    ));

    // 4. Queued message with attachments: [null] fails closed.
    let bad_att_dir = dir.path().join("bad-att-outbox");
    fs::create_dir_all(&bad_att_dir).expect("mkdir");
    fs::write(
        bad_att_dir.join("m1.json"),
        serde_json::json!({
            "schemaVersion": 3,
            "environmentId": "env-1",
            "threadId": "thr-1",
            "messageId": "m1",
            "commandId": "c1",
            "text": "hi",
            "attachments": [null],
            "createdAt": "2026-12-18T00:00:00Z"
        })
        .to_string(),
    )
    .expect("write");
    assert!(matches!(
        store.legacy_import_run(
            1,
            &LegacyImportSources {
                thread_outbox_dir: Some(bad_att_dir),
                ..LegacyImportSources::default()
            },
            100,
        ),
        Err(CacheError::InvalidInput(_))
    ));

    // 5. Non-empty composer draft under an empty key fails closed (never silently dropped).
    let empty_key_draft_db = dir.path().join("empty-key-draft.db");
    {
        let c = Connection::open(&empty_key_draft_db).expect("open");
        c.execute_batch(
            "CREATE TABLE hot_shell_kv (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL, updated_at INTEGER NOT NULL) WITHOUT ROWID;
             INSERT INTO hot_shell_kv VALUES ('hot-shell:v1', '{\"schemaVersion\":1,\"composerDrafts\":{\"\":\"do not lose me\"}}', 10);",
        )
        .expect("seed");
    }
    assert!(matches!(
        store.legacy_import_run(
            1,
            &LegacyImportSources {
                hot_shell_db_path: Some(empty_key_draft_db),
                ..LegacyImportSources::default()
            },
            100,
        ),
        Err(CacheError::InvalidInput(_))
    ));
}
