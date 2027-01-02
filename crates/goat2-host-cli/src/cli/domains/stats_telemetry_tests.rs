use rusqlite::{Connection, params};

use super::*;

#[test]
fn reads_live_uncheckpointed_wal_turns_chronologically_with_deterministic_ties() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("turn-telemetry.sqlite");

    let writer = Connection::open(&db_path).unwrap();
    writer
        .execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE turn_telemetry (
                 session_id TEXT NOT NULL,
                 turn_id TEXT NOT NULL,
                 provider TEXT,
                 model TEXT,
                 turn_seq INTEGER NOT NULL,
                 timestamp_ms INTEGER,
                 promptTokens INTEGER NOT NULL,
                 output_tokens INTEGER NOT NULL,
                 dedup_key TEXT
             );",
        )
        .unwrap();

    // Insert out-of-order timestamps plus exact-timestamp ties while leaving WAL uncheckpointed.
    writer
        .execute(
            "INSERT INTO turn_telemetry VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                "sess-1",
                "turn-late",
                "codex",
                "gpt-5.4",
                3,
                2_000i64,
                900i64,
                50i64,
                Option::<&str>::None
            ],
        )
        .unwrap();
    writer
        .execute(
            "INSERT INTO turn_telemetry VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                "sess-1",
                "turn-tie-b",
                "codex",
                "gpt-5.4",
                2,
                1_000i64,
                400i64,
                20i64,
                Option::<&str>::None
            ],
        )
        .unwrap();
    writer
        .execute(
            "INSERT INTO turn_telemetry VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                "sess-1",
                "turn-tie-a",
                "codex",
                "gpt-5.4",
                2,
                1_000i64,
                300i64,
                15i64,
                Option::<&str>::None
            ],
        )
        .unwrap();
    writer
        .execute(
            "INSERT INTO turn_telemetry VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                "sess-1",
                "turn-first",
                "codex",
                "gpt-5.4",
                1,
                1_000i64,
                200i64,
                10i64,
                Some("dk-1")
            ],
        )
        .unwrap();
    writer
        .execute(
            "INSERT INTO turn_telemetry VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                "sess-1",
                "turn-first",
                "codex",
                "gpt-5.4",
                1,
                1_000i64,
                250i64,
                12i64,
                Some("dk-1")
            ],
        )
        .unwrap();
    writer
        .execute(
            "INSERT INTO turn_telemetry VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                "sess-2",
                "turn-other",
                "claude",
                "claude-opus-4-6",
                1,
                1_500i64,
                600i64,
                30i64,
                Option::<&str>::None
            ],
        )
        .unwrap();

    // Confirm WAL file exists on disk while writer stays open and uncheckpointed.
    assert!(sidecar_path(&db_path, "-wal").is_file());

    let all = read_turn_prompt_tokens_sqlite(&db_path, &TurnTelemetryQuery::default()).unwrap();
    let order: Vec<(&str, &str, u64)> = all
        .iter()
        .map(|r| (r.session_id.as_str(), r.turn_id.as_str(), r.prompt_tokens))
        .collect();
    assert_eq!(
        order,
        vec![
            ("sess-1", "turn-first", 250),
            ("sess-1", "turn-tie-a", 300),
            ("sess-1", "turn-tie-b", 400),
            ("sess-2", "turn-other", 600),
            ("sess-1", "turn-late", 900),
        ]
    );

    let filtered = read_turn_prompt_tokens_sqlite(
        &db_path,
        &TurnTelemetryQuery {
            session_id: Some("sess-1".to_owned()),
            limit: Some(2),
        },
    )
    .unwrap();
    assert_eq!(
        filtered
            .iter()
            .map(|r| r.turn_id.as_str())
            .collect::<Vec<_>>(),
        vec!["turn-tie-b", "turn-late"]
    );
    drop(writer);
}

#[test]
fn reads_usage_ledger_events_schema_and_clamps_negative_values() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("usage-ledger-cursor.sqlite3");

    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch(
        "CREATE TABLE events (
            cursor_id INTEGER NOT NULL,
            seq INTEGER NOT NULL,
            provider TEXT NOT NULL,
            model TEXT NOT NULL,
            session_id TEXT NOT NULL,
            dedup_key TEXT,
            ts_secs INTEGER,
            ts_nanos INTEGER,
            input_tokens INTEGER NOT NULL,
            cache_read_tokens INTEGER NOT NULL,
            cache_write_tokens INTEGER NOT NULL,
            output_tokens INTEGER NOT NULL,
            reasoning_tokens INTEGER NOT NULL,
            PRIMARY KEY (cursor_id, seq)
        ) WITHOUT ROWID;",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO events VALUES (1, 2, 'claude', 'claude-opus-4-6', 's1', NULL, 1767225600, 500000000, 100, 400, 50, 80, 20)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO events VALUES (1, 1, 'claude', 'claude-opus-4-6', 's1', NULL, 1767225600, 500000000, -5, 200, 0, 40, 0)",
        [],
    )
    .unwrap();
    drop(conn);

    let turns = read_turn_prompt_tokens_sqlite(&db_path, &TurnTelemetryQuery::default()).unwrap();
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0].turn_id, "1:1");
    assert_eq!(turns[0].prompt_tokens, 200);
    assert_eq!(turns[1].turn_id, "1:2");
    assert_eq!(turns[1].prompt_tokens, 550);
    assert_eq!(turns[1].timestamp_ms, Some(1_767_225_600_500));
}

#[test]
fn handles_missing_and_symlink_databases_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("absent.sqlite");
    assert_eq!(
        read_turn_prompt_tokens_sqlite(&missing, &TurnTelemetryQuery::default()),
        Err(TelemetryReadError::Missing)
    );

    #[cfg(unix)]
    {
        let target = dir.path().join("real.sqlite");
        let _ = Connection::open(&target).unwrap();
        let link = dir.path().join("link.sqlite");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(matches!(
            read_turn_prompt_tokens_sqlite(&link, &TurnTelemetryQuery::default()),
            Err(TelemetryReadError::Unreadable(_))
        ));
    }
}
