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

    for (sess, turn, prov, model, seq, ts, pt, out, dk) in [
        (
            "sess-1",
            "turn-late",
            "codex",
            "gpt-5.4",
            3,
            2_000i64,
            900i64,
            50i64,
            None,
        ),
        (
            "sess-1",
            "turn-tie-b",
            "codex",
            "gpt-5.4",
            2,
            1_000i64,
            400i64,
            20i64,
            None,
        ),
        (
            "sess-1",
            "turn-tie-a",
            "codex",
            "gpt-5.4",
            2,
            1_000i64,
            300i64,
            15i64,
            None,
        ),
        (
            "sess-1",
            "turn-first",
            "codex",
            "gpt-5.4",
            1,
            1_000i64,
            200i64,
            10i64,
            Some("dk-1"),
        ),
        (
            "sess-1",
            "turn-first",
            "codex",
            "gpt-5.4",
            1,
            1_000i64,
            250i64,
            12i64,
            Some("dk-1"),
        ),
        (
            "sess-2",
            "turn-other",
            "claude",
            "claude-opus-4-6",
            1,
            1_500i64,
            600i64,
            30i64,
            None,
        ),
    ] {
        writer
            .execute(
                "INSERT INTO turn_telemetry VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![sess, turn, prov, model, seq, ts, pt, out, dk],
            )
            .unwrap();
    }

    assert!(sidecar_path(&db_path, "-wal").is_file());

    let all = read_turn_prompt_tokens_sqlite(&db_path, &TurnTelemetryQuery::default()).unwrap();
    assert!(!all.truncated);
    let order: Vec<(&str, &str, u64)> = all
        .turns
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

    // Crossing max_rows retains the NEWEST turns (re-sorted ascending) and marks truncated.
    let capped = read_turn_prompt_tokens_sqlite(
        &db_path,
        &TurnTelemetryQuery {
            session_id: None,
            limit: None,
            max_rows: Some(3),
        },
    )
    .unwrap();
    assert!(capped.truncated);
    assert_eq!(
        capped
            .turns
            .iter()
            .map(|r| r.turn_id.as_str())
            .collect::<Vec<_>>(),
        vec!["turn-tie-b", "turn-other", "turn-late"]
    );

    let filtered = read_turn_prompt_tokens_sqlite(
        &db_path,
        &TurnTelemetryQuery {
            session_id: Some("sess-1".to_owned()),
            limit: Some(2),
            max_rows: None,
        },
    )
    .unwrap();
    assert_eq!(
        filtered
            .turns
            .iter()
            .map(|r| r.turn_id.as_str())
            .collect::<Vec<_>>(),
        vec!["turn-tie-b", "turn-late"]
    );
    drop(writer);
}

#[test]
fn reads_usage_ledger_events_excludes_rollups_and_keeps_newest_above_cap() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("usage-ledger-cursor.sqlite3");

    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch(
        "PRAGMA user_version = 2;
         CREATE TABLE events (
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
    for (seq, sess, dk, ts, inp, cr, cw) in [
        (1, "s1", None, Some(1_767_225_600i64), -5i64, 200i64, 0i64),
        (2, "s1", None, Some(1_767_225_600i64), 100, 400, 50),
        (3, "s1", None, Some(1_767_225_700i64), 300, 100, 0),
        (4, "s1", None, Some(1_767_225_800i64), 500, 0, 0),
        (
            5,
            "archived-rollup",
            Some("archived-rollup:h1"),
            Some(1_767_225_900i64),
            99_999,
            0,
            0,
        ),
        (6, "s1", None, None, 77, 0, 0),
    ] {
        conn.execute(
            "INSERT INTO events VALUES (1, ?1, 'claude', 'claude-opus-4-6', ?2, ?3, ?4, 500000000, ?5, ?6, ?7, 40, 0)",
            params![seq, sess, dk, ts, inp, cr, cw],
        )
        .unwrap();
    }
    drop(conn);

    // Archived hourly rollup is excluded; negative input clamps to 0.
    let all = read_turn_prompt_tokens_sqlite(&db_path, &TurnTelemetryQuery::default()).unwrap();
    assert!(!all.truncated);
    assert_eq!(
        all.turns
            .iter()
            .map(|r| (r.turn_id.as_str(), r.prompt_tokens))
            .collect::<Vec<_>>(),
        vec![
            ("1:1", 200),
            ("1:2", 550),
            ("1:3", 400),
            ("1:4", 500),
            ("1:6", 77)
        ]
    );

    // Above cap, newest timed turns win over older and undated rows.
    let capped = read_turn_prompt_tokens_sqlite(
        &db_path,
        &TurnTelemetryQuery {
            session_id: None,
            limit: None,
            max_rows: Some(2),
        },
    )
    .unwrap();
    assert!(capped.truncated);
    assert_eq!(
        capped
            .turns
            .iter()
            .map(|r| r.turn_id.as_str())
            .collect::<Vec<_>>(),
        vec!["1:3", "1:4"]
    );
}

#[test]
fn handles_missing_symlink_and_integer_created_at_timestamps() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("absent.sqlite");
    assert_eq!(
        read_turn_prompt_tokens_sqlite(&missing, &TurnTelemetryQuery::default()),
        Err(TelemetryReadError::Missing)
    );

    let int_db = dir.path().join("int-ts.sqlite");
    let conn = Connection::open(&int_db).unwrap();
    conn.execute_batch(
        "CREATE TABLE turns (turn_id TEXT PRIMARY KEY, created_at INTEGER, prompt_tokens INTEGER) WITHOUT ROWID;
         INSERT INTO turns VALUES ('t2', 1767225700, 200);
         INSERT INTO turns VALUES ('t1', 1767225600, 100);",
    )
    .unwrap();
    drop(conn);
    let read = read_turn_prompt_tokens_sqlite(&int_db, &TurnTelemetryQuery::default()).unwrap();
    assert_eq!(
        read.turns
            .iter()
            .map(|t| (t.turn_id.as_str(), t.timestamp_ms))
            .collect::<Vec<_>>(),
        vec![
            ("t1", Some(1_767_225_600_000)),
            ("t2", Some(1_767_225_700_000))
        ]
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
