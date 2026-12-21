use rusqlite::Connection;

use crate::fts::{self, FtsSearchQuery, build_safe_fts_query, fts_schema_sql};
use crate::shell_cards::{self, ShellCardUpsert, shell_cards_schema_sql};

fn mem_fts_conn() -> Connection {
    let conn = Connection::open_in_memory().expect("in-memory sqlite");
    conn.execute_batch(shell_cards_schema_sql())
        .expect("shell_cards schema");
    conn.execute_batch(fts_schema_sql()).expect("fts schema");
    conn
}

#[allow(
    clippy::too_many_arguments,
    reason = "concise positional fixture builder for FTS5 card tests"
)]
fn card(
    env: &str,
    id: &str,
    kind: &str,
    title: &str,
    subtitle: &str,
    project: &str,
    owned: bool,
    ts: i64,
) -> ShellCardUpsert {
    ShellCardUpsert {
        environment_id: env.into(),
        thread_id: id.into(),
        kind: kind.into(),
        title: title.into(),
        subtitle: subtitle.into(),
        project_id: project.into(),
        status: "active".into(),
        owned,
        unread_count: 0,
        sort_ts_ms: ts,
        json_blob: "{}".into(),
    }
}

#[test]
fn fts5_triggers_sync_insert_update_delete_and_pass_integrity_check() {
    let conn = mem_fts_conn();
    shell_cards::upsert_cards(
        &conn,
        &[
            card(
                "env-1",
                "t1",
                "thread",
                "Deploy Kubernetes cluster",
                "Staging rollout checklist",
                "infra-prod",
                true,
                100,
            ),
            card(
                "env-1",
                "t2",
                "thread",
                "Fix SQLite WAL checkpoint",
                "Mentions Kubernetes sidecar in subtitle",
                "mobile-native",
                true,
                200,
            ),
            card(
                "env-2",
                "b1",
                "bot",
                "한글 프로젝트 배포 봇",
                "Café résumé review",
                "goat-native",
                false,
                300,
            ),
        ],
    )
    .expect("seed");

    // Weighted BM25 ranks title match (t1) above subtitle-only match (t2).
    let hits = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "kuber".into(),
            ..FtsSearchQuery::default()
        },
    )
    .expect("search");
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].thread_id, "t1");
    assert_eq!(hits[1].thread_id, "t2");

    // Diacritic folding and Unicode/Korean search work cleanly.
    let cafe = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "cafe resume".into(),
            ..FtsSearchQuery::default()
        },
    )
    .expect("diacritics");
    assert_eq!(cafe.len(), 1);
    assert_eq!(cafe[0].thread_id, "b1");

    let ko = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "한글 배포".into(),
            ..FtsSearchQuery::default()
        },
    )
    .expect("korean");
    assert_eq!(ko.len(), 1);
    assert_eq!(ko[0].thread_id, "b1");

    // Owned-only filter excludes unowned b1.
    let owned_ko = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "한글".into(),
            owned_only: true,
            ..FtsSearchQuery::default()
        },
    )
    .expect("owned filter");
    assert!(owned_ko.is_empty());

    // Update t1 title: old term disappears, new term matches, no duplicates.
    shell_cards::upsert_cards(
        &conn,
        &[card(
            "env-1",
            "t1",
            "thread",
            "Migrate Nomad cluster",
            "Staging rollout checklist",
            "infra-prod",
            true,
            400,
        )],
    )
    .expect("update t1");
    let after_update = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "kubernetes".into(),
            ..FtsSearchQuery::default()
        },
    )
    .expect("search after update");
    assert_eq!(after_update.len(), 1);
    assert_eq!(after_update[0].thread_id, "t2");

    let nomad = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "nomad".into(),
            ..FtsSearchQuery::default()
        },
    )
    .expect("search nomad");
    assert_eq!(nomad.len(), 1);
    assert_eq!(nomad[0].thread_id, "t1");

    // Delete t2 and verify FTS integrity passes.
    assert!(shell_cards::delete_card(&conn, "env-1", "t2").expect("delete"));
    let gone = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "kubernetes".into(),
            ..FtsSearchQuery::default()
        },
    )
    .expect("search after delete");
    assert!(gone.is_empty());
    fts::verify_fts_integrity(&conn).expect("fts integrity check");
    fts::rebuild_fts_index(&conn).expect("fts rebuild");
    fts::verify_fts_integrity(&conn).expect("fts integrity after rebuild");
}

#[test]
fn fts5_escaping_never_panics_or_errors_on_adversarial_inputs() {
    let conn = mem_fts_conn();
    shell_cards::upsert_cards(
        &conn,
        &[card(
            "env-1",
            "t1",
            "thread",
            "feat/native-m1-c OR NOT NEAR",
            "quoted \"hello\" : ^ * ()",
            "proj:1",
            true,
            100,
        )],
    )
    .expect("seed");

    let adversarial = [
        "",
        "   \t\n  ",
        "\"\"\"\"\"",
        "***:::^^^---+++((()))",
        "OR",
        "AND NOT NEAR/0 ()",
        "title:foo^2 -bar +baz*",
        "'; DROP TABLE shell_cards; --",
        "hello\0world\x07\x1b[31m",
        "feat/native-m1-c",
        &"token ".repeat(100),
        &"🔥".repeat(600),
    ];

    for raw in adversarial {
        let res = fts::search_shell_cards(
            &conn,
            &FtsSearchQuery {
                query: raw.to_owned(),
                limit: Some(10),
                ..FtsSearchQuery::default()
            },
        );
        assert!(res.is_ok(), "FTS query failed for input {raw:?}: {res:?}");
    }

    // Verify slash-delimited branch name actually matches the seeded card.
    let branch_hits = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "feat/native-m1-c".into(),
            ..FtsSearchQuery::default()
        },
    )
    .expect("branch search");
    assert_eq!(branch_hits.len(), 1);
    assert_eq!(branch_hits[0].thread_id, "t1");

    // Punctuation-only produces None so SQLite MATCH is never invoked.
    assert!(build_safe_fts_query("\"\"\"***:::").is_none());
}

#[test]
fn fts5_integrity_check_detects_external_content_divergence_and_decomposed_unicode_matches() {
    let conn = mem_fts_conn();
    shell_cards::upsert_cards(
        &conn,
        &[card(
            "env-1",
            "t1",
            "thread",
            "caféine synthesis",
            "composed diacritic title",
            "proj-u",
            true,
            100,
        )],
    )
    .expect("seed");

    // Decomposed Unicode query ("cafe\u{0301}ine") must match composed "caféine".
    let decomposed_hits = fts::search_shell_cards(
        &conn,
        &FtsSearchQuery {
            query: "cafe\u{0301}ine".into(),
            ..FtsSearchQuery::default()
        },
    )
    .expect("decomposed search");
    assert_eq!(decomposed_hits.len(), 1);
    assert_eq!(decomposed_hits[0].thread_id, "t1");

    // Deliberately bypass the update trigger to induce external-content divergence.
    conn.execute_batch("DROP TRIGGER shell_cards_au;")
        .expect("drop au trigger");
    conn.execute(
        "UPDATE shell_cards SET title = 'diverged title' WHERE thread_id = 't1'",
        [],
    )
    .expect("bypass update");

    // rank = 1 integrity-check MUST detect the mismatch against backing shell_cards!
    assert!(
        fts::verify_fts_integrity(&conn).is_err(),
        "expected external-content integrity check to catch divergence"
    );

    // Rebuild restores full consistency and passes integrity check.
    fts::rebuild_fts_index(&conn).expect("rebuild");
    fts::verify_fts_integrity(&conn).expect("integrity passes after rebuild");
}

#[test]
fn fts5_update_trigger_skips_unchanged_and_non_fts_updates_and_updates_on_fts_column_changes() {
    let conn = mem_fts_conn();
    let base = card(
        "env-1",
        "t1",
        "thread",
        "Deploy Kubernetes cluster",
        "Staging rollout checklist",
        "infra-prod",
        true,
        100,
    );
    assert_eq!(
        shell_cards::upsert_cards(&conn, std::slice::from_ref(&base)).expect("seed"),
        1
    );

    // 1. Identical re-upsert must perform 0 SQLite changes (0 table writes, 0 FTS5 ops).
    let changes_before_noop = conn.total_changes();
    assert_eq!(
        shell_cards::upsert_cards(&conn, std::slice::from_ref(&base)).expect("noop re-upsert"),
        0
    );
    assert_eq!(
        conn.total_changes() - changes_before_noop,
        0,
        "re-upserting identical card must execute 0 table or FTS5 changes"
    );

    // 2. Updating ONLY non-FTS columns (status, owned, unread_count, sort_ts_ms, json_blob, kind)
    // must update shell_cards (exactly 1 row change) with 0 FTS5 trigger writes!
    let mut non_fts = base.clone();
    non_fts.status = "waiting".into();
    non_fts.owned = false;
    non_fts.unread_count = 9;
    non_fts.sort_ts_ms = 250;
    non_fts.json_blob = "{\"updated\":true}".into();
    non_fts.kind = "inbox".into();

    let changes_before_non_fts = conn.total_changes();
    assert_eq!(
        shell_cards::upsert_cards(&conn, std::slice::from_ref(&non_fts)).expect("non-fts update"),
        1
    );
    assert_eq!(
        conn.total_changes() - changes_before_non_fts,
        1,
        "non-FTS column update must touch only shell_cards (1 change), NOT shell_cards_fts (which would add 2 changes)"
    );
    fts::verify_fts_integrity(&conn).expect("fts integrity after non-fts update");

    // 3. Updating title, subtitle, or project_id MUST fire shell_cards_au and refresh FTS5 hits.
    let mut title_changed = non_fts.clone();
    title_changed.title = "Migrate Nomad cluster".into();
    let changes_before_title = conn.total_changes();
    assert_eq!(
        shell_cards::upsert_cards(&conn, std::slice::from_ref(&title_changed))
            .expect("title update"),
        1
    );
    assert!(
        conn.total_changes() - changes_before_title > 1,
        "title update must fire shell_cards_au and update shell_cards_fts"
    );
    assert!(
        fts::search_shell_cards(
            &conn,
            &FtsSearchQuery {
                query: "kubernetes".into(),
                ..FtsSearchQuery::default()
            },
        )
        .expect("old title absent")
        .is_empty()
    );
    assert_eq!(
        fts::search_shell_cards(
            &conn,
            &FtsSearchQuery {
                query: "nomad".into(),
                ..FtsSearchQuery::default()
            },
        )
        .expect("new title present")
        .len(),
        1
    );

    let mut subtitle_changed = title_changed.clone();
    subtitle_changed.subtitle = "Canary verification gate".into();
    shell_cards::upsert_cards(&conn, std::slice::from_ref(&subtitle_changed))
        .expect("subtitle update");
    assert_eq!(
        fts::search_shell_cards(
            &conn,
            &FtsSearchQuery {
                query: "canary".into(),
                ..FtsSearchQuery::default()
            },
        )
        .expect("subtitle hit")
        .len(),
        1
    );

    let mut project_changed = subtitle_changed.clone();
    project_changed.project_id = "edge-runtime".into();
    shell_cards::upsert_cards(&conn, std::slice::from_ref(&project_changed))
        .expect("project update");
    assert_eq!(
        fts::search_shell_cards(
            &conn,
            &FtsSearchQuery {
                query: "edge-runtime".into(),
                ..FtsSearchQuery::default()
            },
        )
        .expect("project hit")
        .len(),
        1
    );
    fts::verify_fts_integrity(&conn).expect("fts integrity after fts column updates");
}

#[test]
fn sibling_shell_store_migrates_v1_broad_fts_trigger_preserving_data_and_updating_fts() {
    use crate::kv::{KvDurability, KvWrite, kv_schema_sql};
    use crate::legacy_import::{SHELL_STORE_SCHEMA_VERSION, SiblingShellStore};
    use crate::{CacheConfig, ReadClass, WriteClass};

    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("shell-store.sqlite");

    // Seed a genuine v1 shell-store.sqlite with the legacy broad `AFTER UPDATE ON shell_cards` trigger.
    {
        let conn = Connection::open(&db_path).expect("open raw v1");
        conn.execute_batch("PRAGMA journal_mode = WAL;")
            .expect("wal");
        conn.execute_batch(kv_schema_sql()).expect("kv schema");
        conn.execute_batch(shell_cards_schema_sql())
            .expect("cards schema");
        conn.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS shell_cards_fts USING fts5(
                title,
                subtitle,
                project_id,
                environment_id UNINDEXED,
                thread_id UNINDEXED,
                kind UNINDEXED,
                content='shell_cards',
                content_rowid='rowid',
                tokenize='unicode61 remove_diacritics 2'
            );
            CREATE TRIGGER IF NOT EXISTS shell_cards_ai AFTER INSERT ON shell_cards BEGIN
                INSERT INTO shell_cards_fts (rowid, title, subtitle, project_id, environment_id, thread_id, kind)
                VALUES (new.rowid, new.title, new.subtitle, new.project_id, new.environment_id, new.thread_id, new.kind);
            END;
            CREATE TRIGGER IF NOT EXISTS shell_cards_ad AFTER DELETE ON shell_cards BEGIN
                INSERT INTO shell_cards_fts (shell_cards_fts, rowid, title, subtitle, project_id, environment_id, thread_id, kind)
                VALUES ('delete', old.rowid, old.title, old.subtitle, old.project_id, old.environment_id, old.thread_id, old.kind);
            END;
            CREATE TRIGGER IF NOT EXISTS shell_cards_au AFTER UPDATE ON shell_cards BEGIN
                INSERT INTO shell_cards_fts (shell_cards_fts, rowid, title, subtitle, project_id, environment_id, thread_id, kind)
                VALUES ('delete', old.rowid, old.title, old.subtitle, old.project_id, old.environment_id, old.thread_id, old.kind);
                INSERT INTO shell_cards_fts (rowid, title, subtitle, project_id, environment_id, thread_id, kind)
                VALUES (new.rowid, new.title, new.subtitle, new.project_id, new.environment_id, new.thread_id, new.kind);
            END;",
        )
        .expect("seed legacy v1 fts schema");

        crate::kv::set(
            &conn,
            &KvWrite {
                namespace: "ui".into(),
                key: "route".into(),
                value: "/threads".into(),
                durability: KvDurability::Durable,
                expires_at_ms: None,
                updated_at_ms: 50,
            },
        )
        .expect("seed v1 kv");
        shell_cards::upsert_cards(
            &conn,
            &[card(
                "env-1",
                "t1",
                "thread",
                "Legacy Phoenix Service",
                "Initial subtitle",
                "proj-legacy",
                true,
                100,
            )],
        )
        .expect("seed v1 card");
        conn.pragma_update(None, "user_version", 1_i64)
            .expect("pin v1");
    }

    // Open through SiblingShellStore: must migrate v1 -> v2 atomically without losing data.
    let store = SiblingShellStore::open(&db_path, 1, CacheConfig::default()).expect("open migrate");
    let kv = store
        .kv_get(1, ReadClass::Required, "ui", "route", 100)
        .expect("kv_get")
        .expect("kv preserved");
    assert_eq!(kv.value, "/threads");

    let initial_hits = store
        .fts_search(
            1,
            ReadClass::Required,
            &FtsSearchQuery {
                query: "phoenix".into(),
                ..FtsSearchQuery::default()
            },
        )
        .expect("search before update");
    assert_eq!(initial_hits.len(), 1);
    assert_eq!(initial_hits[0].thread_id, "t1");

    // Re-upserting identical card reports 0 modified rows.
    let existing = store
        .cards_get(1, ReadClass::Required, "env-1", "t1")
        .expect("cards_get")
        .expect("t1 exists");
    assert_eq!(
        store
            .cards_upsert(1, WriteClass::Essential, vec![existing.clone()])
            .expect("noop upsert"),
        0
    );

    // Updating title on migrated DB MUST update FTS5 search results.
    let mut renamed = existing;
    renamed.title = "Modern Falcon Engine".into();
    assert_eq!(
        store
            .cards_upsert(1, WriteClass::Essential, vec![renamed])
            .expect("rename upsert"),
        1
    );
    assert!(
        store
            .fts_search(
                1,
                ReadClass::Required,
                &FtsSearchQuery {
                    query: "phoenix".into(),
                    ..FtsSearchQuery::default()
                },
            )
            .expect("old title gone")
            .is_empty()
    );
    assert_eq!(
        store
            .fts_search(
                1,
                ReadClass::Required,
                &FtsSearchQuery {
                    query: "falcon".into(),
                    ..FtsSearchQuery::default()
                },
            )
            .expect("new title found")
            .len(),
        1
    );
    store
        .fts_verify_integrity(1, WriteClass::Essential)
        .expect("fts integrity on migrated db");
    let _ = store.quiesce_and_close(1, 200);

    // Verify user_version upgraded to v2 and trigger SQL is narrowed with OF + WHEN guard,
    // and that a non-FTS update on the migrated DB produces only 1 SQLite change (0 FTS writes).
    let raw = Connection::open(&db_path).expect("reopen raw");
    let version: i64 = raw
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .expect("user_version");
    assert_eq!(version, SHELL_STORE_SCHEMA_VERSION);
    assert!(version >= 2, "migrated shell_store must be schema v2+");

    let trigger_sql: String = raw
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = 'shell_cards_au'",
            [],
            |r| r.get(0),
        )
        .expect("trigger sql");
    assert!(
        trigger_sql.contains("AFTER UPDATE OF title, subtitle, project_id"),
        "expected narrowed OF columns in trigger SQL, got: {trigger_sql}"
    );
    assert!(
        trigger_sql.contains("WHEN"),
        "expected WHEN change-guard in trigger SQL, got: {trigger_sql}"
    );

    let mut non_fts = shell_cards::get_card(&raw, "env-1", "t1")
        .expect("get t1")
        .expect("t1 exists");
    non_fts.sort_ts_ms = 999;
    let before = raw.total_changes();
    assert_eq!(
        shell_cards::upsert_cards(&raw, &[non_fts]).expect("non-fts on migrated"),
        1
    );
    assert_eq!(
        raw.total_changes() - before,
        1,
        "migrated trigger must execute 0 FTS5 ops on non-FTS column update"
    );
}
