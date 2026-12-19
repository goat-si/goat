use std::fs;
use std::path::Path;

use rusqlite::Connection;

use crate::CacheConfig;
use crate::error::CacheError;
use crate::legacy_import::{LegacyImportSources, SiblingShellStore};
use crate::sibling_store::SHELL_STORE_FILENAME;

fn create_note_db(path: &Path, payload: &str) {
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
    conn.execute(
        "INSERT INTO note_outbox VALUES ('env-1', 'a.md', ?1, 1)",
        [payload],
    )
    .expect("insert");
}

#[test]
fn glob_filter_catches_sqlite_prefix_user_tables_and_strict_nested_schemas_fail_closed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = SiblingShellStore::open(
        dir.path().join(SHELL_STORE_FILENAME),
        1,
        CacheConfig::default(),
    )
    .expect("open");

    // 1. Table named `SQLiteDocuments` MUST NOT be hidden by LIKE `_` wildcard.
    let sqlite_like_db = dir.path().join("sqlite-docs.db");
    {
        let c = Connection::open(&sqlite_like_db).expect("open");
        c.execute_batch(
            "CREATE TABLE note_outbox (
                 environment_id TEXT NOT NULL,
                 path TEXT NOT NULL,
                 payload TEXT NOT NULL,
                 updated_at INTEGER NOT NULL,
                 PRIMARY KEY (environment_id, path)
             ) WITHOUT ROWID;
             CREATE TABLE SQLiteDocuments (id INTEGER PRIMARY KEY, body TEXT);",
        )
        .expect("seed");
        let valid_note = serde_json::json!({
            "environmentId": "env-1",
            "path": "a.md",
            "body": "ok",
            "baseRevision": null,
            "localUpdatedAt": 1,
            "state": "pending",
            "current": null,
            "inFlight": null
        })
        .to_string();
        c.execute(
            "INSERT INTO note_outbox VALUES ('env-1', 'a.md', ?1, 1)",
            [valid_note],
        )
        .expect("insert");
        c.execute("INSERT INTO SQLiteDocuments VALUES (1, 'important')", [])
            .expect("insert doc");
    }
    assert!(matches!(
        store.legacy_import_run(
            1,
            &LegacyImportSources {
                client_db_path: Some(sqlite_like_db),
                ..LegacyImportSources::default()
            },
            100,
        ),
        Err(CacheError::InvalidInput(_))
    ));

    // 2. Invalid baseRevision ("bad"), incomplete conflict `current`, and invalid inFlight.status fail closed.
    for (name, payload) in [
        (
            "bad-rev.db",
            serde_json::json!({
                "environmentId": "env-1",
                "path": "a.md",
                "body": "hi",
                "baseRevision": "bad",
                "localUpdatedAt": 1,
                "state": "pending",
                "current": null,
                "inFlight": null
            }),
        ),
        (
            "bad-current.db",
            serde_json::json!({
                "environmentId": "env-1",
                "path": "a.md",
                "body": "hi",
                "baseRevision": null,
                "localUpdatedAt": 1,
                "state": "conflict",
                "current": {
                    "path": "a.md",
                    "title": "t",
                    "body": "b",
                    "revision": "0000000000000000000000000000000000000000000000000000000000000000"
                },
                "inFlight": null
            }),
        ),
        (
            "bad-inflight-status.db",
            serde_json::json!({
                "environmentId": "env-1",
                "path": "a.md",
                "body": "hi",
                "baseRevision": null,
                "localUpdatedAt": 1,
                "state": "pending",
                "current": null,
                "inFlight": {
                    "body": "hi",
                    "baseRevision": null,
                    "localUpdatedAt": 1,
                    "status": "not-a-note-status"
                }
            }),
        ),
    ] {
        let p = dir.path().join(name);
        create_note_db(&p, &payload.to_string());
        assert!(
            matches!(
                store.legacy_import_run(
                    1,
                    &LegacyImportSources {
                        client_db_path: Some(p),
                        ..LegacyImportSources::default()
                    },
                    100,
                ),
                Err(CacheError::InvalidInput(_))
            ),
            "expected fail-closed for {name}"
        );
    }

    // 3. Image attachment with numeric dataUrl alongside valid fileUri fails closed.
    let bad_img_dir = dir.path().join("bad-img-outbox");
    fs::create_dir_all(&bad_img_dir).expect("mkdir");
    fs::write(
        bad_img_dir.join("m1.json"),
        serde_json::json!({
            "schemaVersion": 3,
            "environmentId": "env-1",
            "threadId": "thr-1",
            "messageId": "m1",
            "commandId": "c1",
            "text": "hi",
            "attachments": [{
                "id": "a1",
                "type": "image",
                "name": "pic.png",
                "mimeType": "image/png",
                "sizeBytes": 128,
                "previewUri": "file:///p.png",
                "fileUri": "file:///f.png",
                "dataUrl": 12345
            }],
            "createdAt": "2026-12-18T00:00:00Z"
        })
        .to_string(),
    )
    .expect("write");
    assert!(matches!(
        store.legacy_import_run(
            1,
            &LegacyImportSources {
                thread_outbox_dir: Some(bad_img_dir),
                ..LegacyImportSources::default()
            },
            100,
        ),
        Err(CacheError::InvalidInput(_))
    ));
}
