use std::fs;
use std::path::Path;
use std::sync::{Arc, Barrier};
use std::thread;

use rusqlite::Connection;

use crate::error::CacheError;
use crate::fts::FtsSearchQuery;
use crate::legacy_import::{
    AppGroupEntry, CUTOVER_NAMESPACE, CUTOVER_PHASE_KEY, CUTOVER_REPORT_KEY, LegacyImportSources,
    MAX_LEGACY_ROWS, MigrationPhase, SiblingShellStore,
};
use crate::sibling_store::SHELL_STORE_FILENAME;
use crate::{CacheConfig, ReadClass, WriteClass};

fn create_legacy_hot_shell_db(path: &Path) {
    let conn = Connection::open(path).expect("create legacy hot-shell db");
    conn.execute_batch(
        "CREATE TABLE hot_shell_kv (
            key TEXT PRIMARY KEY NOT NULL,
            value TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        ) WITHOUT ROWID;",
    )
    .expect("schema");
    let snapshot = serde_json::json!({
        "schemaVersion": 1,
        "savedAt": 5000,
        "lastRoute": "/threads/thr-1",
        "activeMachineId": "env-1",
        "machines": [],
        "cards": [
            {
                "environmentId": "env-1",
                "threadId": "thr-1",
                "projectId": "proj-alpha",
                "title": "Legacy Thread Alpha",
                "status": "waiting",
                "updatedAtMs": 4900,
                "preview": "Needs approval"
            }
        ],
        "pinnedBots": [
            {
                "environmentId": "env-1",
                "botId": "bot-ops",
                "name": "Ops Assistant",
                "pinned": true,
                "unreadCount": 2
            }
        ],
        "inboxCounts": { "needsYou": 1, "unread": 2, "pendingApprovals": 1 },
        "cursors": {},
        "composerDrafts": {
            "env-1:thr-1": "Draft reply text"
        },
        "outboxCount": 1
    });
    conn.execute(
        "INSERT INTO hot_shell_kv (key, value, updated_at) VALUES (?1, ?2, ?3)",
        rusqlite::params!["hot-shell:v1", snapshot.to_string(), 5000_i64],
    )
    .expect("insert snapshot");
    conn.execute(
        "INSERT INTO hot_shell_kv (key, value, updated_at) VALUES (?1, ?2, ?3)",
        rusqlite::params![
            "goat.catalog.metadata.v2",
            "{\"schemaVersion\":2,\"metadataDocumentRaw\":\"{}\"}",
            4800_i64
        ],
    )
    .expect("insert catalog metadata");
    conn.execute(
        "INSERT INTO hot_shell_kv (key, value, updated_at) VALUES (?1, ?2, ?3)",
        rusqlite::params!["goat.mobile.part12.v1", "retired", 1000_i64],
    )
    .expect("insert retired key");
    conn.execute(
        "INSERT INTO hot_shell_kv (key, value, updated_at) VALUES (?1, ?2, ?3)",
        rusqlite::params!["ephemeral:cursor", "cursor-123", 4700_i64],
    )
    .expect("insert volatile key");
}

fn valid_note_payload(env: &str, path: &str, body: &str, ts: i64) -> String {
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

fn valid_queued_message_json(msg_id: &str) -> String {
    serde_json::json!({
        "schemaVersion": 3,
        "environmentId": "env-1",
        "threadId": "thr-1",
        "messageId": msg_id,
        "commandId": "cmd-1",
        "text": "hello",
        "attachments": [],
        "createdAt": "2026-12-18T00:00:00Z"
    })
    .to_string()
}

fn create_legacy_client_db(path: &Path) {
    let conn = Connection::open(path).expect("create legacy client db");
    conn.execute_batch(
        "CREATE TABLE note_outbox (
            environment_id TEXT NOT NULL,
            path TEXT NOT NULL,
            payload TEXT NOT NULL,
            updated_at INTEGER NOT NULL,
            PRIMARY KEY (environment_id, path)
        ) WITHOUT ROWID;
        CREATE TABLE client_preferences (
            singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
            payload TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        );",
    )
    .expect("client db schema");
    conn.execute(
        "INSERT INTO note_outbox (environment_id, path, payload, updated_at) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![
            "env-1",
            "notes/todo.md",
            valid_note_payload("env-1", "notes/todo.md", "sync me", 4950),
            4950_i64
        ],
    )
    .expect("insert note_outbox");
    conn.execute(
        "INSERT INTO client_preferences (singleton, payload, updated_at) VALUES (1, ?1, ?2)",
        rusqlite::params!["{\"theme\":\"dark\"}", 4960_i64],
    )
    .expect("insert preferences");
}

#[test]
fn legacy_import_reads_only_imports_idempotently_and_survives_clear_volatile() {
    let dir = tempfile::tempdir().expect("tempdir");
    let hot_shell_path = dir.path().join("goat-hot-shell.db");
    let client_db_path = dir.path().join("goat-client.db");
    let outbox_dir = dir.path().join("thread-outbox");
    fs::create_dir_all(&outbox_dir).expect("mkdir outbox");
    let msg_path = outbox_dir.join("msg-1.json");
    fs::write(&msg_path, valid_queued_message_json("msg-1")).expect("write msg");

    create_legacy_hot_shell_db(&hot_shell_path);
    create_legacy_client_db(&client_db_path);

    let hot_before = fs::read(&hot_shell_path).expect("read hot before");
    let client_before = fs::read(&client_db_path).expect("read client before");

    let store = SiblingShellStore::open(
        dir.path().join(SHELL_STORE_FILENAME),
        1,
        CacheConfig::default(),
    )
    .expect("open sibling store");

    // Cannot confirm cleanup before import has run.
    assert!(matches!(
        store.legacy_import_confirm_cleanup(1, 6000),
        Err(CacheError::InvalidInput(_))
    ));

    let sources = LegacyImportSources {
        hot_shell_db_path: Some(hot_shell_path.clone()),
        client_db_path: Some(client_db_path.clone()),
        thread_outbox_dir: Some(outbox_dir.clone()),
        app_group_entries: vec![AppGroupEntry {
            key: "share.pending.1".into(),
            value: "{\"url\":\"https://goat.si\"}".into(),
        }],
    };

    let report = store.legacy_import_run(1, &sources, 6000).expect("import");
    assert_eq!(report.phase, Some(MigrationPhase::ImportedPendingCleanup));
    assert_eq!(report.imported_shell_cards, 2); // 1 thread card + 1 pinned bot
    assert_eq!(report.imported_outbox_entries, 2); // 1 note_outbox + 1 valid thread-outbox json
    assert_eq!(report.imported_drafts, 1);
    // hot_shell_kv had 4 rows minus 1 retired = 3, plus 1 client_preferences + 1 app_group = 5
    assert_eq!(report.imported_kv_entries, 5);
    assert_eq!(
        report.cleanup_manifest.note_outbox_keys,
        vec!["[\"env-1\",\"notes/todo.md\"]"]
    );
    assert_eq!(
        report.cleanup_manifest.app_group_keys,
        vec!["share.pending.1"]
    );
    assert_eq!(report.cleanup_manifest.legacy_file_paths.len(), 3); // 2 DBs + 1 valid json

    // Legacy files were NEVER mutated or deleted during import!
    assert_eq!(fs::read(&hot_shell_path).expect("hot after"), hot_before);
    assert_eq!(
        fs::read(&client_db_path).expect("client after"),
        client_before
    );
    assert!(msg_path.is_file());

    // Imported cards are searchable via FTS5 immediately.
    let hits = store
        .fts_search(
            1,
            ReadClass::Required,
            &FtsSearchQuery {
                query: "Legacy Alpha".into(),
                ..FtsSearchQuery::default()
            },
        )
        .expect("fts search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].thread_id, "thr-1");

    // clear_volatile wipes ephemeral legacy_kv but preserves catalog metadata, drafts, outbox, and cutover marker!
    let cleared = store
        .kv_clear_volatile(1, WriteClass::Essential)
        .expect("clear");
    assert!(cleared >= 1);
    assert!(
        store
            .kv_get(
                1,
                ReadClass::Required,
                "legacy_kv",
                "ephemeral:cursor",
                6000
            )
            .expect("get")
            .is_none()
    );
    assert!(
        store
            .kv_get(
                1,
                ReadClass::Required,
                "catalog",
                "goat.catalog.metadata.v2",
                6000
            )
            .expect("get")
            .is_some()
    );
    assert!(
        store
            .kv_get(
                1,
                ReadClass::Required,
                "composer_drafts",
                "env-1:thr-1",
                6000
            )
            .expect("get")
            .is_some()
    );
    assert!(
        store
            .kv_get(
                1,
                ReadClass::Required,
                "note_outbox",
                "[\"env-1\",\"notes/todo.md\"]",
                6000
            )
            .expect("get")
            .is_some()
    );

    // Repeat import is an idempotent no-op even if legacy sources are now gone.
    fs::remove_file(&hot_shell_path).expect("remove legacy hot");
    let repeat = store
        .legacy_import_run(1, &sources, 6100)
        .expect("idempotent repeat");
    assert_eq!(repeat, report);

    // Confirm cleanup advances phase to Complete and is idempotent.
    let done = store
        .legacy_import_confirm_cleanup(1, 6200)
        .expect("confirm");
    assert_eq!(done.phase, Some(MigrationPhase::Complete));
    let done_again = store
        .legacy_import_confirm_cleanup(1, 6300)
        .expect("confirm again");
    assert_eq!(done_again, done);
}

#[test]
fn legacy_import_recovers_after_interrupted_importing_crash_and_is_race_free() {
    let dir = tempfile::tempdir().expect("tempdir");
    let hot_shell_path = dir.path().join("goat-hot-shell.db");
    create_legacy_hot_shell_db(&hot_shell_path);

    let sibling_path = dir.path().join(SHELL_STORE_FILENAME);
    let store =
        Arc::new(SiblingShellStore::open(&sibling_path, 1, CacheConfig::default()).expect("open"));

    // Simulate a previous crash that left cutover/phase stuck at `importing` via raw SQLite.
    {
        let raw = Connection::open(&sibling_path).expect("raw open");
        raw.execute(
            "INSERT OR REPLACE INTO kv_entries (namespace, key, value, durable, expires_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, 1, NULL, 100)",
            rusqlite::params![CUTOVER_NAMESPACE, CUTOVER_PHASE_KEY, "\"importing\""],
        )
        .expect("seed interrupted phase");
    }

    let sources = LegacyImportSources {
        hot_shell_db_path: Some(hot_shell_path),
        ..LegacyImportSources::default()
    };

    // Two threads race to recover & run the import concurrently.
    let barrier = Arc::new(Barrier::new(2));
    let s1 = Arc::clone(&store);
    let src1 = sources.clone();
    let b1 = Arc::clone(&barrier);
    let t1 = thread::spawn(move || {
        b1.wait();
        s1.legacy_import_run(1, &src1, 200)
    });
    let s2 = Arc::clone(&store);
    let src2 = sources;
    let b2 = Arc::clone(&barrier);
    let t2 = thread::spawn(move || {
        b2.wait();
        s2.legacy_import_run(1, &src2, 200)
    });

    let r1 = t1.join().expect("join t1").expect("import 1");
    let r2 = t2.join().expect("join t2").expect("import 2");
    assert_eq!(r1.phase, Some(MigrationPhase::ImportedPendingCleanup));
    assert_eq!(r1, r2);
    assert_eq!(r1.imported_shell_cards, 2);
}

#[test]
fn legacy_import_fails_closed_on_overflow_corrupt_outbox_and_missing_report() {
    let dir = tempfile::tempdir().expect("tempdir");

    // 1. Overflow (> MAX_LEGACY_ROWS) in durable note_outbox MUST fail closed without advancing phase.
    let overflow_db = dir.path().join("overflow-client.db");
    {
        let conn = Connection::open(&overflow_db).expect("open overflow db");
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
        let tx = conn.unchecked_transaction().expect("tx");
        {
            let mut stmt = tx
                .prepare("INSERT INTO note_outbox VALUES ('env-1', ?1, ?2, ?3)")
                .expect("prepare");
            for i in 0..=(MAX_LEGACY_ROWS as i64) {
                let p = format!("n/{i}.md");
                stmt.execute(rusqlite::params![
                    &p,
                    valid_note_payload("env-1", &p, "body", i),
                    i
                ])
                .expect("insert");
            }
        }
        tx.commit().expect("commit");
    }

    let store = SiblingShellStore::open(
        dir.path().join(SHELL_STORE_FILENAME),
        1,
        CacheConfig::default(),
    )
    .expect("open store");
    let overflow_err = store.legacy_import_run(
        1,
        &LegacyImportSources {
            client_db_path: Some(overflow_db),
            ..LegacyImportSources::default()
        },
        1000,
    );
    assert!(matches!(overflow_err, Err(CacheError::InvalidInput(_))));
    assert_eq!(
        store
            .legacy_import_status(1, ReadClass::Required, 1000)
            .expect("status")
            .phase,
        None
    );

    // 2. Corrupt thread-outbox JSON MUST fail closed rather than silently authorizing deletion.
    let bad_outbox = dir.path().join("bad-outbox");
    fs::create_dir_all(&bad_outbox).expect("mkdir");
    fs::write(bad_outbox.join("broken.json"), "{corrupt").expect("write");
    assert!(matches!(
        store.legacy_import_run(
            1,
            &LegacyImportSources {
                thread_outbox_dir: Some(bad_outbox),
                ..LegacyImportSources::default()
            },
            1000
        ),
        Err(CacheError::InvalidInput(_))
    ));

    // 3. Clean WAL-mode legacy DB must NOT acquire new -wal / -shm sidecar files during read-only import.
    let wal_dir = tempfile::tempdir().expect("wal dir");
    let clean_wal_db = wal_dir.path().join("clean-wal-hot.db");
    {
        let conn = Connection::open(&clean_wal_db).expect("open");
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE hot_shell_kv (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL, updated_at INTEGER NOT NULL) WITHOUT ROWID;
             INSERT INTO hot_shell_kv VALUES ('goat.catalog.metadata.v2', '{}', 42);
             PRAGMA wal_checkpoint(TRUNCATE);",
        )
        .expect("seed clean wal");
    }
    let wal_sidecar = wal_dir.path().join("clean-wal-hot.db-wal");
    let shm_sidecar = wal_dir.path().join("clean-wal-hot.db-shm");
    assert!(!wal_sidecar.exists());
    assert!(!shm_sidecar.exists());

    let sibling_path = wal_dir.path().join(SHELL_STORE_FILENAME);
    let wal_store =
        SiblingShellStore::open(&sibling_path, 1, CacheConfig::default()).expect("open wal store");
    let rep = wal_store
        .legacy_import_run(
            1,
            &LegacyImportSources {
                hot_shell_db_path: Some(clean_wal_db),
                ..LegacyImportSources::default()
            },
            2000,
        )
        .expect("import clean wal");
    assert_eq!(rep.phase, Some(MigrationPhase::ImportedPendingCleanup));
    assert!(
        !wal_sidecar.exists(),
        "read-only import created -wal sidecar"
    );
    assert!(
        !shm_sidecar.exists(),
        "read-only import created -shm sidecar"
    );

    // 4. Deleting persisted cutover/report MUST fail closed on status and confirm_cleanup!
    {
        let raw = Connection::open(&sibling_path).expect("raw open");
        raw.execute(
            "DELETE FROM kv_entries WHERE namespace = ?1 AND key = ?2",
            rusqlite::params![CUTOVER_NAMESPACE, CUTOVER_REPORT_KEY],
        )
        .expect("delete report");
    }
    assert!(matches!(
        wal_store.legacy_import_status(1, ReadClass::Required, 2100),
        Err(CacheError::InvalidInput(_))
    ));
    assert!(matches!(
        wal_store.legacy_import_confirm_cleanup(1, 2100),
        Err(CacheError::InvalidInput(_))
    ));
}
