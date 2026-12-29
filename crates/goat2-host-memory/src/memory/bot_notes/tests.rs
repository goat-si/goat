use super::index::configure_auto_vacuum;
use super::migrate::migrate_legacy_bot_notes_checked;
use super::*;
use crate::bot::notes::NOTES_HEADER;
use std::fs;
use std::time::Duration;

#[test]
fn list_write_concurrency_size_secret_and_bot_id_validation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");

    for bad in [
        "",
        ".hidden",
        "..",
        "a/b",
        "a\\b",
        "a..b",
        "bot with space",
        "bot\0id",
        "bot\nid",
        &"a".repeat(MAX_BOT_ID_LEN + 1),
    ] {
        assert!(
            matches!(
                validate_bot_id(bad),
                Err(BotNotesError::InvalidBotId { .. })
            ),
            "expected InvalidBotId for {bad:?}"
        );
        assert!(matches!(
            store.list_bot_notes(bad),
            Err(BotNotesError::InvalidBotId { .. })
        ));
    }

    assert_eq!(bot_scope_key("ops-bot"), "bot:ops-bot");

    let initial = store.list_bot_notes("ops-bot").expect("initial list");
    assert_eq!(initial.revision, None);
    assert!(initial.notes.is_empty());

    let body_first = format!("{NOTES_HEADER}- 2026-12-01: Deploy staging on Fridays.\n");
    let after_first = store
        .write_bot_notes("ops-bot", &body_first, None)
        .expect("first write");
    assert!(after_first.revision.is_some());
    assert_eq!(after_first.notes.len(), 1);
    assert_eq!(after_first.notes[0].text, "Deploy staging on Fridays.");

    let stale = store.write_bot_notes("ops-bot", &body_first, Some("stale-rev"));
    assert!(matches!(stale, Err(BotNotesError::Changed)));

    let oversized = "x".repeat((NOTES_SCAN_BYTES as usize) + 1);
    let too_large = store.write_bot_notes("ops-bot", &oversized, after_first.revision.as_deref());
    assert!(matches!(too_large, Err(BotNotesError::TooLarge { .. })));

    let fake_pem = format!(
        "{NOTES_HEADER}- 2026-12-01: -----BEGIN {} PRIVATE KEY-----\n",
        "TEST"
    );
    let secret_err = store.write_bot_notes("ops-bot", &fake_pem, after_first.revision.as_deref());
    assert!(matches!(
        secret_err,
        Err(BotNotesError::SecretRefused { .. })
    ));

    let body_second =
        format!("{body_first}- 2026-12-02: Run smoke tests before tagging releases.\n");
    let after_second = store
        .write_bot_notes("ops-bot", &body_second, after_first.revision.as_deref())
        .expect("second write");
    assert_eq!(after_second.notes.len(), 2);
    assert_ne!(after_second.revision, after_first.revision);
}

#[test]
fn excludes_superseded_replaces_notes_from_search_hits() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");

    let body = format!(
        "{NOTES_HEADER}\
         - 2026-12-01: Gateway listens on port 8080 (asked in req_1)\n\
         - 2026-12-02: Gateway listens on port 9090 (asked in req_2) (replaces: \"Gateway listens on port 8080\")\n\
         - 2026-12-03: Health endpoint is /healthz (asked in req_3)\n"
    );
    let written = store
        .write_bot_notes("gateway-bot", &body, None)
        .expect("write notes");
    assert_eq!(written.notes.len(), 3);
    assert_eq!(written.notes[0].replaced_by, Some(1));
    assert_eq!(written.notes[1].replaced_by, None);

    let old_port = store
        .search_bot_notes("gateway-bot", "8080", 10)
        .expect("search old port");
    assert_eq!(old_port.total_notes, 3);
    assert_eq!(old_port.active_notes, 2);
    assert!(
        old_port.hits.is_empty(),
        "superseded note must not appear in search hits"
    );

    let new_port = store
        .search_bot_notes("gateway-bot", "9090", 10)
        .expect("search new port");
    assert_eq!(new_port.total_notes, 3);
    assert_eq!(new_port.active_notes, 2);
    assert_eq!(new_port.hits.len(), 1);
    assert_eq!(new_port.hits[0].note_index, 1);
    assert_eq!(new_port.hits[0].text, "Gateway listens on port 9090");
}

#[test]
fn enforces_strict_per_bot_isolation_and_partition_removal() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");

    let notes_a = format!("{NOTES_HEADER}- 2026-12-01: Alpha canary key aurora-signal.\n");
    let notes_b = format!("{NOTES_HEADER}- 2026-12-01: Beta canary key boreal-beacon.\n");
    store
        .write_bot_notes("bot-alpha", &notes_a, None)
        .expect("write alpha");
    store
        .write_bot_notes("bot-beta", &notes_b, None)
        .expect("write beta");

    let alpha_hits = store
        .search_bot_notes("bot-alpha", "aurora-signal", 10)
        .expect("search alpha");
    assert_eq!(alpha_hits.hits.len(), 1);
    assert_eq!(alpha_hits.hits[0].bot_id, "bot-alpha");
    assert_eq!(alpha_hits.hits[0].scope, "bot:bot-alpha");

    let cross_leak = store
        .search_bot_notes("bot-beta", "aurora-signal", 10)
        .expect("search beta for alpha term");
    assert!(cross_leak.hits.is_empty());

    store
        .remove_bot_index("bot-alpha")
        .expect("remove alpha index");

    let beta_still_works = store
        .search_bot_notes("bot-beta", "boreal-beacon", 10)
        .expect("beta search unaffected");
    assert_eq!(beta_still_works.hits.len(), 1);
    assert_eq!(beta_still_works.hits[0].bot_id, "bot-beta");
}

#[test]
fn short_token_search_recalls_ascii_and_korean_terms_without_cross_bot_leaks() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");
    let alpha = format!(
        "{NOTES_HEADER}\
         - 2026-12-01: EU and UK release rules.\n\
         - 2026-12-02: AI review is required before 결제 approval.\n"
    );
    let beta = format!("{NOTES_HEADER}- 2026-12-01: EU belongs only to beta.\n");
    store
        .write_bot_notes("short-alpha", &alpha, None)
        .expect("write alpha");
    store
        .write_bot_notes("short-beta", &beta, None)
        .expect("write beta");

    for query in ["EU", "UK", "AI", "결제"] {
        let result = store
            .search_bot_notes("short-alpha", query, 10)
            .expect("short-token search");
        assert!(!result.hits.is_empty(), "expected a hit for {query}");
        assert!(result.hits.iter().all(|hit| hit.bot_id == "short-alpha"));
        assert!(result.hits.iter().all(|hit| hit.scope == "bot:short-alpha"));
    }
    let cross_bot = store
        .search_bot_notes("short-beta", "UK", 10)
        .expect("cross-bot short-token search");
    assert!(cross_bot.hits.is_empty());
}

#[test]
fn cjk_tokenization_and_multilingual_bm25_search() {
    let ko_tokens = tokenize_cjk_aware("배포에서 서버를 김철수님께 전달");
    assert!(ko_tokens.contains(&"배포".to_owned()));
    assert!(ko_tokens.contains(&"서버".to_owned()));
    assert!(ko_tokens.contains(&"김철수".to_owned()));

    let ja_tokens = tokenize_cjk_aware("デプロイ設定と東京サーバー");
    assert!(ja_tokens.contains(&"デプ".to_owned()));
    assert!(ja_tokens.contains(&"設定".to_owned()));
    assert!(ja_tokens.contains(&"東京".to_owned()));
    assert!(ja_tokens.contains(&"サー".to_owned()));

    let zh_tokens = tokenize_cjk_aware("数据库配置与记忆检索");
    assert!(zh_tokens.contains(&"数据".to_owned()));
    assert!(zh_tokens.contains(&"配置".to_owned()));
    assert!(zh_tokens.contains(&"记忆".to_owned()));
    assert!(zh_tokens.contains(&"检索".to_owned()));

    let dir = tempfile::tempdir().expect("tempdir");
    let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");
    let body = format!(
        "{NOTES_HEADER}\
         - 2026-12-01: 배포에서 문제가 생기면 김철수님께 보고하고 서버를 재시작한다.\n\
         - 2026-12-02: 東京サーバーのデプロイ設定は毎朝9時に確認する。\n\
         - 2026-12-03: 数据库配置变更后必须验证记忆检索准确率。\n\
         - 2026-12-04: English fallback note for mixed Deploy_Blue Tokyo pipeline.\n"
    );
    store
        .write_bot_notes("multi-bot", &body, None)
        .expect("write multilingual notes");

    let ko_res = store
        .search_bot_notes("multi-bot", "김철수 서버 배포", 5)
        .expect("korean search");
    assert!(!ko_res.hits.is_empty());
    assert_eq!(ko_res.hits[0].note_index, 0);

    let ja_res = store
        .search_bot_notes("multi-bot", "デプロイ設定", 5)
        .expect("japanese search");
    assert!(!ja_res.hits.is_empty());
    assert_eq!(ja_res.hits[0].note_index, 1);

    let ja_srv = store
        .search_bot_notes("multi-bot", "東京サーバー", 5)
        .expect("japanese server search");
    assert!(!ja_srv.hits.is_empty());
    assert_eq!(ja_srv.hits[0].note_index, 1);

    let zh_db = store
        .search_bot_notes("multi-bot", "数据库配置", 5)
        .expect("chinese db search");
    assert!(!zh_db.hits.is_empty());
    assert_eq!(zh_db.hits[0].note_index, 2);

    let zh_mem = store
        .search_bot_notes("multi-bot", "记忆检索", 5)
        .expect("chinese memory search");
    assert!(!zh_mem.hits.is_empty());
    assert_eq!(zh_mem.hits[0].note_index, 2);

    let mixed = store
        .search_bot_notes("multi-bot", "deploy_blue pipeline", 5)
        .expect("english mixed search");
    assert!(!mixed.hits.is_empty());
    assert_eq!(mixed.hits[0].note_index, 3);
}

#[test]
fn deletes_and_transparently_rebuilds_derived_sqlite_index() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");
    let body =
        format!("{NOTES_HEADER}- 2026-12-01: Authoritative markdown survives index deletion.\n");
    store
        .write_bot_notes("rebuild-bot", &body, None)
        .expect("write note");
    assert!(store.index_db_path().is_file());

    remove_sqlite_files(store.index_db_path());
    assert!(!store.index_db_path().exists());

    let rebuilt = store
        .search_bot_notes("rebuild-bot", "survives index deletion", 5)
        .expect("search rebuilds index");
    assert!(store.index_db_path().is_file());
    assert_eq!(rebuilt.hits.len(), 1);
    assert_eq!(
        rebuilt.hits[0].text,
        "Authoritative markdown survives index deletion."
    );
    assert_eq!(rebuilt.hits[0].match_kind, MemoryMatchKind::Exact);
}

#[test]
fn bot_notes_enables_incremental_auto_vacuum_and_checkpoints_wal() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");
    let db_path = store.index_db_path().to_path_buf();

    // Keep an idle connection open so WAL mode retains `-wal` across operations.
    let observer = Connection::open(&db_path).expect("open observer");
    let auto_vacuum: i64 = observer
        .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
        .expect("query auto_vacuum");
    assert_eq!(
        auto_vacuum, 2,
        "expected bot_notes.sqlite auto_vacuum = INCREMENTAL (2)"
    );
    let journal_mode: String = observer
        .pragma_query_value(None, "journal_mode", |r| r.get(0))
        .expect("query journal_mode");
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");

    let payload = "p".repeat(4096);
    for i in 0..32 {
        let bot_id = format!("hygiene-bot-{i}");
        let body = format!("{NOTES_HEADER}- 2026-12-01: hygiene note {i} {payload}\n");
        store
            .write_bot_notes(&bot_id, &body, None)
            .expect("write bot notes");
    }
    for i in 0..24 {
        store
            .remove_bot_index(&format!("hygiene-bot-{i}"))
            .expect("remove bot index");
    }

    let freelist_before: i64 = observer
        .pragma_query_value(None, "freelist_count", |r| r.get(0))
        .expect("query freelist_before");
    assert!(
        freelist_before > 20,
        "expected > 20 freelist pages before vacuum, got {freelist_before}"
    );

    // Concurrent reader transaction must not block maintenance.
    {
        let reader = Connection::open(&db_path).expect("open reader");
        reader.execute_batch("BEGIN DEFERRED;").expect("begin read");
        let _: i64 = reader
            .query_row("SELECT COUNT(*) FROM bot_note_meta", [], |r| r.get(0))
            .expect("read under tx");
        store.maintain(true);
        reader.execute_batch("COMMIT;").expect("end read");
    }

    store.maintain(true);

    let freelist_after: i64 = observer
        .pragma_query_value(None, "freelist_count", |r| r.get(0))
        .expect("query freelist_after");
    assert!(
        freelist_before - freelist_after >= 20,
        "expected incremental_vacuum to free >= 20 pages in one pass (before={freelist_before}, after={freelist_after})"
    );

    let mut wal_name = db_path.as_os_str().to_owned();
    wal_name.push("-wal");
    let wal_path = PathBuf::from(wal_name);
    if wal_path.exists() {
        assert_eq!(
            fs::metadata(&wal_path).expect("wal metadata").len(),
            0,
            "expected bot_notes.sqlite-wal to be truncated to 0 bytes after maintenance"
        );
    }

    let surviving = store
        .search_bot_notes("hygiene-bot-31", "hygiene note 31", 5)
        .expect("surviving bot searchable");
    assert_eq!(surviving.hits.len(), 1);
}

#[test]
fn bot_notes_migrates_legacy_auto_vacuum_none_to_incremental() {
    let dir = tempfile::tempdir().expect("tempdir");
    let index_dir = dir.path().join(INDEX_REL_DIR);
    fs::create_dir_all(&index_dir).expect("create index dir");
    let db_path = dir.path().join(INDEX_REL_PATH);
    {
        let legacy = Connection::open(&db_path).expect("open legacy");
        legacy
            .pragma_update(None, "journal_mode", "WAL")
            .expect("wal");
        legacy
            .execute_batch(
                "CREATE TABLE legacy_marker (id INTEGER PRIMARY KEY, label TEXT NOT NULL);
                     INSERT INTO legacy_marker (id, label) VALUES (1, 'preserved');",
            )
            .expect("legacy table");
        let mode: i64 = legacy
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .expect("query legacy mode");
        assert_eq!(mode, 0);
    }

    let _store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");
    let raw = Connection::open(&db_path).expect("reopen raw");
    let mode: i64 = raw
        .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
        .expect("query migrated mode");
    assert_eq!(
        mode, 2,
        "legacy bot_notes.sqlite should migrate to INCREMENTAL (2)"
    );
    let preserved: String = raw
        .query_row("SELECT label FROM legacy_marker WHERE id = 1", [], |r| {
            r.get(0)
        })
        .expect("legacy row preserved");
    assert_eq!(preserved, "preserved");
}

#[test]
fn bot_notes_legacy_auto_vacuum_skips_fast_on_lock_and_does_not_retry_in_process() {
    use std::time::Instant;

    // 1) WAL-mode legacy DB with an active write lock: opening and reading UnifiedBotNotesStore
    //    must skip VACUUM immediately (0ms busy_timeout) instead of stalling 5s, and must not
    //    retry VACUUM on subsequent operations in the same process.
    let dir = tempfile::tempdir().expect("tempdir");
    let index_dir = dir.path().join(INDEX_REL_DIR);
    fs::create_dir_all(&index_dir).expect("create index dir");
    let db_path = dir.path().join(INDEX_REL_PATH);
    {
        let legacy = Connection::open(&db_path).expect("open legacy");
        legacy
            .pragma_update(None, "journal_mode", "WAL")
            .expect("wal");
        legacy
            .execute_batch(
                "CREATE TABLE bot_note_meta (
                        bot_id TEXT PRIMARY KEY,
                        scope TEXT NOT NULL,
                        revision TEXT,
                        total_notes INTEGER NOT NULL,
                        active_notes INTEGER NOT NULL,
                        updated_at TEXT NOT NULL
                     );
                     CREATE TABLE bot_note_rows (
                        bot_id TEXT NOT NULL,
                        scope TEXT NOT NULL,
                        note_index INTEGER NOT NULL,
                        date TEXT,
                        text TEXT NOT NULL,
                        tokens TEXT NOT NULL,
                        PRIMARY KEY (bot_id, note_index)
                     );
                     CREATE VIRTUAL TABLE bot_note_fts USING fts5(
                        bot_id UNINDEXED,
                        scope UNINDEXED,
                        note_index UNINDEXED,
                        text,
                        tokens,
                        tokenize = 'trigram'
                     );
                     INSERT INTO bot_note_meta (bot_id, scope, revision, total_notes, active_notes, updated_at)
                     VALUES ('locked-bot', 'bot:locked-bot', NULL, 0, 0, '2026-12-01T00:00:00Z');",
            )
            .expect("legacy schema");
        let mode: i64 = legacy
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .expect("query legacy mode");
        assert_eq!(mode, 0);
    }

    let blocker = Connection::open(&db_path).expect("open blocker");
    blocker
        .execute_batch("BEGIN IMMEDIATE;")
        .expect("begin write lock");
    // Prove the write lock is held before timing anything: a second writer fails at once.
    let probe = Connection::open(&db_path).expect("open probe");
    probe
        .busy_timeout(Duration::ZERO)
        .expect("probe busy timeout");
    let probe_err = probe
        .execute_batch("BEGIN IMMEDIATE;")
        .expect_err("the blocker must hold the write lock");
    assert!(
        matches!(
            &probe_err,
            rusqlite::Error::SqliteFailure(e, _) if e.code == rusqlite::ErrorCode::DatabaseBusy
        ),
        "probe writer must see the blocker's lock: {probe_err}"
    );
    drop(probe);

    // Time only the guarded section: the first VACUUM attempt for this path, on a connection set
    // up as open_and_init_db sets it up. Waiting on the lock would take the whole busy timeout;
    // skipping it takes a few pragmas. (Timing the whole store open also timed schema setup and
    // disk syncs, which lost the race on a loaded machine.)
    let conn = Connection::open(&db_path).expect("open conn");
    conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))
        .expect("set busy timeout");
    let started = Instant::now();
    configure_auto_vacuum(&conn, &db_path).expect("configure under write lock");
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(500),
        "VACUUM under a write lock must be skipped at once, not wait out the busy timeout (took {elapsed:?})"
    );
    let restored_timeout: i64 = conn
        .pragma_query_value(None, "busy_timeout", |r| r.get(0))
        .expect("query busy_timeout");
    assert_eq!(restored_timeout, SQLITE_BUSY_TIMEOUT_MS as i64);
    drop(conn);

    // The store still opens and reads under the lock. Its open finds the path already attempted
    // and does not try VACUUM again; it must not wait out the busy timeout on anything else.
    let started_open = Instant::now();
    let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");
    let listed = store.list_bot_notes("locked-bot").expect("list notes");
    let elapsed_open = started_open.elapsed();
    assert!(listed.notes.is_empty());
    assert!(
        elapsed_open < Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS),
        "opening/reading legacy DB under lock must not block for 5s (took {elapsed_open:?})"
    );

    blocker.execute_batch("ROLLBACK;").expect("end write lock");
    drop(blocker);

    // Subsequent operations in the same store/process must not retry VACUUM: with the lock gone a
    // retry would succeed and switch auto_vacuum to INCREMENTAL (2), so the mode staying 0 below
    // is the proof.
    let listed_again = store.list_bot_notes("locked-bot").expect("list again");
    assert!(listed_again.notes.is_empty());

    let raw = Connection::open(&db_path).expect("reopen raw");
    let mode: i64 = raw
        .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
        .expect("query auto_vacuum after operations");
    assert_eq!(
        mode, 0,
        "failed legacy auto_vacuum migration should not be retried within the same process"
    );

    // 2) Rollback-journal legacy DB with a concurrent reader holding a read transaction:
    //    configure_auto_vacuum skips VACUUM immediately, restores busy_timeout, and does not
    //    retry after the reader commits.
    let reader_dir = tempfile::tempdir().expect("reader tempdir");
    let reader_db = reader_dir.path().join("legacy_reader.sqlite");
    {
        let legacy = Connection::open(&reader_db).expect("open legacy rollback db");
        legacy
            .execute_batch(
                "CREATE TABLE marker (id INTEGER PRIMARY KEY);
                     INSERT INTO marker (id) VALUES (1);",
            )
            .expect("create marker");
        let mode: i64 = legacy
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .expect("query mode");
        assert_eq!(mode, 0);
    }

    let reader = Connection::open(&reader_db).expect("open reader");
    reader
        .execute_batch("BEGIN DEFERRED;")
        .expect("begin read tx");
    let count: i64 = reader
        .query_row("SELECT COUNT(*) FROM marker", [], |r| r.get(0))
        .expect("read under tx");
    assert_eq!(count, 1);

    let conn = Connection::open(&reader_db).expect("open conn");
    conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))
        .expect("set busy timeout");
    let started_reader = Instant::now();
    configure_auto_vacuum(&conn, &reader_db).expect("configure under reader");
    let elapsed_reader = started_reader.elapsed();
    assert!(
        elapsed_reader < Duration::from_millis(500),
        "configure_auto_vacuum under concurrent reader must not block for 5s (took {elapsed_reader:?})"
    );
    let restored_timeout: i64 = conn
        .pragma_query_value(None, "busy_timeout", |r| r.get(0))
        .expect("query busy_timeout");
    assert_eq!(restored_timeout, SQLITE_BUSY_TIMEOUT_MS as i64);

    reader.execute_batch("COMMIT;").expect("commit read tx");
    drop(reader);

    configure_auto_vacuum(&conn, &reader_db).expect("second configure skips retry");
    let reader_mode: i64 = conn
        .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
        .expect("query reader db auto_vacuum");
    assert_eq!(
        reader_mode, 0,
        "failed legacy auto_vacuum migration under concurrent reader must not retry in process"
    );
}

#[test]
fn migration_preserves_distinct_provenance_and_records_legacy_history() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = notes::legacy_notes_path(dir.path(), "provenance-bot");
    let canonical = notes::v2_notes_path(dir.path(), "provenance-bot");
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::create_dir_all(canonical.parent().unwrap()).unwrap();
    let old = "- 2026-12-01: Same note. (asked in old)\n";
    let current = "- 2026-12-01: Same note. (asked in new)\n";
    fs::write(&legacy, old).unwrap();
    fs::write(&canonical, current).unwrap();
    migrate_legacy_bot_notes(dir.path(), "provenance-bot").unwrap();
    let merged = fs::read_to_string(&canonical).unwrap();
    assert!(merged.contains("Earlier notes"));
    assert!(merged.contains(old));
    assert!(merged.contains(current));
    let logical = "bots/provenance-bot/MEMORY.md";
    let page_id = goat2_memory::io::resolve_page_id(logical, &merged, Some(current));
    let history =
        goat2_memory::history::read_history_for_page(&dir.path().join("memory"), &page_id, logical)
            .unwrap();
    assert!(history.iter().any(|entry| entry.content == old));
    assert_eq!(
        migrate_legacy_bot_notes(dir.path(), "provenance-bot").unwrap(),
        BotNotesMigrationOutcome::NoOp
    );
    assert_eq!(fs::read_to_string(&canonical).unwrap(), merged);
    let root = dir.path().join("memory");
    let runs = goat2_memory::history::read_history_runs(&root).unwrap();
    let run = runs.iter().find(|run| run.actor == "migration").unwrap();
    let mut store = goat2_memory::MemoryStore::open(&root, "test-device").unwrap();
    store.revert_run(&run.run_id, None, "test").unwrap();
    assert_eq!(fs::read_to_string(&canonical).unwrap(), current);
}

#[test]
fn migration_verification_failure_keeps_legacy_and_retry_has_one_run() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = notes::legacy_notes_path(dir.path(), "retry-bot");
    let canonical = notes::v2_notes_path(dir.path(), "retry-bot");
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::create_dir_all(canonical.parent().unwrap()).unwrap();
    let old = "- 2026-12-01: old (asked in old)\n";
    let current = "- 2026-12-02: current (asked in new)\n";
    fs::write(&legacy, old).unwrap();
    fs::write(&canonical, current).unwrap();
    let failed = migrate_legacy_bot_notes_checked(dir.path(), "retry-bot", || {
        Err(BotNotesError::Memory(MemoryError::InvalidRequest(
            "injected verification failure".into(),
        )))
    });
    assert!(failed.is_err());
    assert_eq!(fs::read_to_string(&legacy).unwrap(), old);
    let once = fs::read_to_string(&canonical).unwrap();
    assert!(once.contains(old));
    migrate_legacy_bot_notes(dir.path(), "retry-bot").unwrap();
    assert!(!legacy.exists());
    assert_eq!(fs::read_to_string(&canonical).unwrap(), once);
    let runs = goat2_memory::history::read_history_runs(&dir.path().join("memory")).unwrap();
    assert_eq!(runs.iter().filter(|r| r.actor == "migration").count(), 1);
    assert_eq!(
        migrate_legacy_bot_notes(dir.path(), "retry-bot").unwrap(),
        BotNotesMigrationOutcome::NoOp
    );
}

#[test]
fn migrates_legacy_bot_notes_fresh_idempotently_and_uses_canonical_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let legacy_path = notes::legacy_notes_path(dir.path(), "ops-bot");
    let canonical_path = notes::v2_notes_path(dir.path(), "ops-bot");
    fs::create_dir_all(legacy_path.parent().unwrap()).unwrap();
    let legacy_body = format!("{NOTES_HEADER}- 2026-12-01: Run canary check before deploy.\n");
    fs::write(&legacy_path, &legacy_body).unwrap();

    let first = migrate_legacy_bot_notes(dir.path(), "ops-bot").expect("fresh migration");
    assert_eq!(first, BotNotesMigrationOutcome::MigratedLegacyToCanonical);
    assert!(!legacy_path.exists(), "legacy file should be cleaned up");
    assert!(canonical_path.is_file(), "canonical file must exist");
    assert_eq!(fs::read_to_string(&canonical_path).unwrap(), legacy_body);

    // Second run is a clean idempotent no-op.
    let second = migrate_legacy_bot_notes(dir.path(), "ops-bot").expect("idempotent second");
    assert_eq!(second, BotNotesMigrationOutcome::NoOp);
    assert_eq!(fs::read_to_string(&canonical_path).unwrap(), legacy_body);

    // UnifiedBotNotesStore reads and writes canonical path seamlessly.
    let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");
    let hits = store
        .search_bot_notes("ops-bot", "canary check", 5)
        .expect("search migrated canonical note");
    assert_eq!(hits.hits.len(), 1);
    assert_eq!(hits.hits[0].text, "Run canary check before deploy.");
}

#[test]
fn migrates_identical_and_divergent_bot_notes_losslessly() {
    let dir = tempfile::tempdir().expect("tempdir");

    // 1. Identical content -> DeduplicatedIdentical.
    let leg_same = notes::legacy_notes_path(dir.path(), "same-bot");
    let can_same = notes::v2_notes_path(dir.path(), "same-bot");
    fs::create_dir_all(leg_same.parent().unwrap()).unwrap();
    fs::create_dir_all(can_same.parent().unwrap()).unwrap();
    fs::write(&leg_same, "- 2026-12-01: Identical rule.\r\n").unwrap();
    fs::write(&can_same, "- 2026-12-01: Identical rule.\n").unwrap();
    let out_same = migrate_legacy_bot_notes(dir.path(), "same-bot").expect("dedup identical");
    assert_eq!(out_same, BotNotesMigrationOutcome::DeduplicatedIdentical);
    assert!(!leg_same.exists());
    assert_eq!(
        fs::read_to_string(&can_same).unwrap(),
        "- 2026-12-01: Identical rule.\n"
    );

    // 2. Divergent content -> lossless merge preserving all canonical + unique legacy lines.
    let leg_div = notes::legacy_notes_path(dir.path(), "div-bot");
    let can_div = notes::v2_notes_path(dir.path(), "div-bot");
    fs::create_dir_all(leg_div.parent().unwrap()).unwrap();
    fs::create_dir_all(can_div.parent().unwrap()).unwrap();
    fs::write(
        &can_div,
        "## Current\n- 2026-12-01: Shared duplicated note.\n- 2026-12-02: Canonical only note.\n",
    )
    .unwrap();
    fs::write(
        &leg_div,
        format!(
            "{NOTES_HEADER}## Archive\n- 2026-12-01: Shared duplicated note.\n- 2026-11-28: Legacy unique note alpha.\n- 2026-11-29: Legacy unique note beta.\n"
        ),
    )
    .unwrap();

    let out_div = migrate_legacy_bot_notes(dir.path(), "div-bot").expect("merge divergent");
    assert_eq!(
        out_div,
        BotNotesMigrationOutcome::MergedDivergent { appended_lines: 2 }
    );
    assert!(!leg_div.exists());
    let merged = fs::read_to_string(&can_div).unwrap();
    assert!(merged.contains("## Current"));
    assert!(merged.contains("## Archive"));
    assert!(merged.contains("Canonical only note."));
    assert!(merged.contains("Legacy unique note alpha."));
    assert!(merged.contains("Legacy unique note beta."));
    assert_eq!(
        merged.matches("Shared duplicated note.").count(),
        1,
        "duplicate line must not be appended twice: {merged}"
    );
}

#[cfg(unix)]
#[test]
fn migration_refuses_symlinks_on_legacy_and_canonical_paths() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().expect("tempdir");
    let outside = tempfile::tempdir().expect("outside dir");
    let secret_target = outside.path().join("secret.md");
    fs::write(&secret_target, "DO NOT TOUCH\n").unwrap();

    // 1. Symlink at legacy file path -> SymlinkRefused.
    let leg_dir = dir.path().join("bots").join("sym-legacy");
    fs::create_dir_all(&leg_dir).unwrap();
    symlink(&secret_target, leg_dir.join("MEMORY.md")).unwrap();
    let err1 = migrate_legacy_bot_notes(dir.path(), "sym-legacy");
    assert!(
        matches!(err1, Err(BotNotesError::SymlinkRefused { .. })),
        "expected SymlinkRefused for legacy symlink, got {err1:?}"
    );
    assert_eq!(
        fs::read_to_string(&secret_target).unwrap(),
        "DO NOT TOUCH\n"
    );

    // 2. Symlink at canonical file path -> SymlinkRefused, legacy preserved, target untouched.
    let leg2 = notes::legacy_notes_path(dir.path(), "sym-canon");
    fs::create_dir_all(leg2.parent().unwrap()).unwrap();
    fs::write(&leg2, "- 2026-12-01: Safe legacy note.\n").unwrap();
    let can2_dir = dir.path().join("memory").join("bots").join("sym-canon");
    fs::create_dir_all(&can2_dir).unwrap();
    symlink(&secret_target, can2_dir.join("MEMORY.md")).unwrap();
    let err2 = migrate_legacy_bot_notes(dir.path(), "sym-canon");
    assert!(
        matches!(err2, Err(BotNotesError::SymlinkRefused { .. })),
        "expected SymlinkRefused for canonical symlink, got {err2:?}"
    );
    assert!(leg2.is_file(), "legacy file must not be deleted on failure");
    assert_eq!(
        fs::read_to_string(&secret_target).unwrap(),
        "DO NOT TOUCH\n"
    );
}

#[test]
fn a_shared_folder_gets_a_rollback_journal() {
    let dir = tempfile::tempdir().unwrap();
    goat2_host_kit::sqlite_journal::testing::opens_in_rollback(dir.path(), "notes.sqlite", |dir| {
        super::index::open_and_init_db(&dir.join("notes.sqlite")).unwrap();
    });
}

#[test]
fn cached_index_connection_recovers_after_external_file_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).unwrap();
    store
        .write_bot_notes("bot-replace", "- 2026-12-29: initial cached note\n", None)
        .unwrap();
    let initial_hits = store
        .search_bot_notes("bot-replace", "initial cached", 5)
        .unwrap();
    assert_eq!(initial_hits.hits.len(), 1);

    // Externally unlink + recreate bot_notes.sqlite at the exact same path (new inode) while
    // `store` still holds its cached Connection.
    let db_path = store.index_db_path().to_path_buf();
    super::index::remove_sqlite_files(&db_path);
    let fresh = super::index::open_and_init_db(&db_path).unwrap();
    drop(fresh);

    // Both search (resyncing from authoritative markdown) and subsequent writes must reopen the
    // new inode cleanly rather than reading stale unlinked data or failing with
    // SQLITE_READONLY_DBMOVED.
    let after_replace_hits = store
        .search_bot_notes("bot-replace", "initial cached", 5)
        .unwrap();
    assert_eq!(after_replace_hits.hits.len(), 1);

    store
        .write_bot_notes(
            "bot-replace",
            "- 2026-12-29: initial cached note\n- 2026-12-29: post replacement note\n",
            after_replace_hits.revision.as_deref(),
        )
        .unwrap();
    let updated_hits = store
        .search_bot_notes("bot-replace", "post replacement", 5)
        .unwrap();
    assert_eq!(updated_hits.hits.len(), 1);
}

#[cfg(unix)]
#[test]
fn cached_index_connection_refuses_external_symlink_replacement() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("outside.sqlite");
    fs::write(&target, b"").unwrap();

    let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).unwrap();
    store
        .write_bot_notes("bot-sym", "- 2026-12-29: safe note\n", None)
        .unwrap();

    // Replace the index DB with a symlink while the cached connection is still held.
    let db_path = store.index_db_path().to_path_buf();
    super::index::remove_sqlite_files(&db_path);
    symlink(&target, &db_path).unwrap();

    let err = store.search_bot_notes("bot-sym", "safe", 5);
    assert!(
        matches!(err, Err(BotNotesError::SymlinkRefused { .. })),
        "expected SymlinkRefused after external symlink swap, got {err:?}"
    );
}
