use chrono::FixedOffset;
use goat2_contracts::{CardFile, ThreadCard, ThreadId};
use goat2_thread_store::{Store, StoreOptions};
use rusqlite::{Connection, params};
use serde_json::json;

use super::*;
use crate::cli::args::{CliCommand, parse as parse_cli};
use crate::cli::output::format_outcome;
use crate::cli::{EXIT_ERROR, EXIT_OK};

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn make_thread_created(title: &str, model: &str) -> goat2_contracts::ThreadCreated {
    serde_json::from_value(json!({
        "kind": "user",
        "title": title,
        "followUpMode": "steer",
        "engine": {
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": model},
            "runtimeMode": "full-access",
            "cwd": "/work"
        }
    }))
    .unwrap()
}

fn write_card_file(data_dir: &Path, id: &str, kind: &str, model: &str, activity_at: &str) {
    let dir = data_dir.join("threads").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let card: ThreadCard = serde_json::from_value(json!({
        "id": id,
        "kind": kind,
        "title": format!("Thread {id}"),
        "projectId": null,
        "botId": null,
        "parent": null,
        "engine": {
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": model},
            "runtimeMode": "full-access",
            "cwd": "/work"
        },
        "engineRef": null,
        "status": "idle",
        "needsYou": null,
        "latestAnswerExcerpt": "",
        "children": {"running": 0, "total": 0},
        "followUpMode": "steer",
        "archivedAt": null,
        "lastActivityAt": activity_at,
        "updatedAt": activity_at,
        "epoch": "00000000-0000-4000-8000-000000000001",
        "appliedSeq": 1,
        "cardSeq": 1,
        "contextUsage": {"usedTokens": 1200}
    }))
    .unwrap();
    let file = CardFile {
        v: 1,
        card,
        fold: Default::default(),
    };
    std::fs::write(dir.join("card.json"), serde_json::to_vec(&file).unwrap()).unwrap();
}

#[test]
fn parses_stats_flags_and_rejects_invalid_options() {
    assert_eq!(
        parse_cli(args(&["stats"])).unwrap().command,
        CliCommand::Stats(StatsCli::default())
    );
    assert_eq!(
        parse_cli(args(&[
            "stats",
            "--days",
            "30",
            "--no-cache",
            "--telemetry-db=/tmp/t.sqlite",
            "--session",
            "s-1",
            "--turns=5"
        ]))
        .unwrap()
        .command,
        CliCommand::Stats(StatsCli {
            days: 30,
            no_cache: true,
            telemetry_db: Some(PathBuf::from("/tmp/t.sqlite")),
            session: Some("s-1".to_owned()),
            turns_limit: 5,
        })
    );
    for bad in [
        &["stats", "--days", "0"][..],
        &["stats", "--days", "abc"],
        &["stats", "--turns", "999999"],
        &["stats", "--bogus"],
        &["stats", "--session"],
    ] {
        assert!(parse_cli(args(bad)).is_err(), "{bad:?}");
    }
}

#[test]
fn multi_day_single_thread_log_records_all_active_days_and_streaks() {
    let dir = tempfile::tempdir().unwrap();
    write_card_file(
        dir.path(),
        "t-long",
        "bot",
        "claude-opus-4-6",
        "2027-01-02T14:00:00Z",
    );
    let log_lines = [
        json!({"v": 1, "epoch": "00000000-0000-4000-8000-000000000001"}),
        json!({"seq": 1, "at": "2026-12-22T09:00:00Z", "event": {"type": "run.finished", "runId": "r1", "outcome": "completed", "tokenUsage": {"usedTokens": 400}}}),
        json!({"seq": 2, "at": "2026-12-29T14:00:00Z", "event": {"type": "run.finished", "runId": "r2", "outcome": "completed", "tokenUsage": {"usedTokens": 500}}}),
        json!({"seq": 3, "at": "2027-01-02T14:00:00Z", "event": {"type": "run.finished", "runId": "r3", "outcome": "completed", "tokenUsage": {"usedTokens": 600}}}),
    ]
    .iter()
    .map(Value::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    std::fs::write(dir.path().join("threads/t-long/goat.jsonl"), log_lines).unwrap();

    let now = DateTime::parse_from_rfc3339("2027-01-02T15:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let utc = FixedOffset::east_opt(0).unwrap();
    let out = execute_in_tz(
        dir.path(),
        &StatsCli {
            days: 14,
            ..Default::default()
        },
        now,
        &utc,
    );
    let CliOutcome::Applied(val) = out else {
        panic!("expected Applied: {out:?}");
    };
    assert_eq!(val["stats"]["totalThreads"], 1);
    assert_eq!(val["stats"]["totalEvents"], 3);
    assert_eq!(val["stats"]["totalTokens"], 1500);
    assert_eq!(val["stats"]["heatmap"]["activeDays"], 3);
    assert_eq!(val["stats"]["streaks"]["currentWeeks"], 2);
    assert_eq!(val["stats"]["rhythm"]["peakHour"], 14);
}

#[test]
fn computes_stats_hits_warm_cache_invalidates_on_epoch_or_tz_and_reads_wal_telemetry() {
    let dir = tempfile::tempdir().unwrap();
    write_card_file(
        dir.path(),
        "t-1",
        "user",
        "claude-opus-4-6",
        "2026-12-28T09:00:00Z",
    );
    write_card_file(dir.path(), "t-2", "bot", "gpt-5.4", "2027-01-01T14:00:00Z");
    write_card_file(
        dir.path(),
        "t-3",
        "worker",
        "gemini-4-neon",
        "2027-01-02T14:30:00Z",
    );

    let db_path = dir.path().join("telemetry.sqlite");
    let writer = Connection::open(&db_path).unwrap();
    writer
        .execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE turn_telemetry (
                 session_id TEXT, turn_id TEXT, turn_seq INTEGER,
                 timestamp_ms INTEGER, promptTokens INTEGER, output_tokens INTEGER
             );",
        )
        .unwrap();
    writer
        .execute(
            "INSERT INTO turn_telemetry VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params!["s-1", "turn-2", 2, 2000i64, 1500i64, 200i64],
        )
        .unwrap();
    writer
        .execute(
            "INSERT INTO turn_telemetry VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params!["s-1", "turn-1", 1, 1000i64, 800i64, 100i64],
        )
        .unwrap();

    let now = DateTime::parse_from_rfc3339("2027-01-02T15:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let utc = FixedOffset::east_opt(0).unwrap();
    let kst = FixedOffset::east_opt(9 * 3600).unwrap();
    let cmd = StatsCli {
        days: 14,
        no_cache: false,
        telemetry_db: Some(db_path),
        session: None,
        turns_limit: 10,
    };

    let out1 = execute_in_tz(dir.path(), &cmd, now, &utc);
    let CliOutcome::Applied(val1) = &out1 else {
        panic!("expected Applied: {out1:?}");
    };
    assert_eq!(val1["cacheHit"], false);
    assert!(dir.path().join("cache/activity-stats-cache.json").is_file());
    assert_eq!(val1["stats"]["totalThreads"], 3);
    assert_eq!(val1["telemetry"]["summary"]["turns"], 2);
    assert_eq!(val1["telemetry"]["summary"]["totalPromptTokens"], 2300);

    let surface_sum: u64 = val1["stats"]["surfaceShares"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["percent"].as_u64().unwrap())
        .sum();
    let model_sum: u64 = val1["stats"]["modelShares"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["percent"].as_u64().unwrap())
        .sum();
    assert_eq!(surface_sum, 100);
    assert_eq!(model_sum, 100);

    // Same epoch and timezone hits cache.
    let CliOutcome::Applied(val2) = execute_in_tz(dir.path(), &cmd, now, &utc) else {
        panic!("expected Applied");
    };
    assert_eq!(val2["cacheHit"], true);

    // Different timezone invalidates cache even when local date is still 2027-01-02.
    let early_now = DateTime::parse_from_rfc3339("2027-01-02T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let CliOutcome::Applied(val_tz) = execute_in_tz(dir.path(), &cmd, early_now, &kst) else {
        panic!("expected Applied");
    };
    assert_eq!(val_tz["cacheHit"], false);

    // Adding a new thread changes epoch and invalidates cache.
    write_card_file(
        dir.path(),
        "t-4",
        "user",
        "claude-opus-4-6",
        "2026-12-23T10:00:00Z",
    );
    let out3 = execute_in_tz(dir.path(), &cmd, now, &utc);
    let CliOutcome::Applied(val3) = &out3 else {
        panic!("expected Applied: {out3:?}");
    };
    assert_eq!(val3["cacheHit"], false);
    assert_ne!(val3["epoch"], val1["epoch"]);
    assert_eq!(val3["stats"]["totalThreads"], 4);

    let cli_cmd = CliCommand::Stats(cmd);
    let json_rendered = format_outcome(&out3, Some(&cli_cmd), true);
    assert_eq!(json_rendered.exit_code, EXIT_OK);
    let parsed_json: Value = serde_json::from_str(&json_rendered.stdout).unwrap();
    assert_eq!(parsed_json["status"], "ok");

    let human_rendered = format_outcome(&out3, Some(&cli_cmd), false);
    assert_eq!(human_rendered.exit_code, EXIT_OK);
    assert!(human_rendered.stdout.contains("Totals (all-time):"));
    assert!(human_rendered.stdout.contains("Streaks (ISO Mon):"));
    assert!(
        human_rendered
            .stdout
            .contains("Surface shares (all-time, 100%):")
    );
    assert!(
        human_rendered
            .stdout
            .contains("Per-turn promptTokens: 2 turns")
    );

    let bad_cmd = StatsCli {
        telemetry_db: Some(dir.path().join("does-not-exist.sqlite")),
        ..Default::default()
    };
    assert_eq!(
        execute_in_tz(dir.path(), &bad_cmd, now, &utc).exit_code(),
        EXIT_ERROR
    );
    drop(writer);
}

#[test]
fn reads_cards_sqlite_while_store_lock_is_held_by_running_host() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = Store::open(dir.path(), StoreOptions::default()).unwrap();
    store
        .create_thread(
            Some(ThreadId::new("t-live")),
            make_thread_created("Live thread", "claude-opus-4-6"),
        )
        .unwrap();

    let now = DateTime::parse_from_rfc3339("2027-01-02T12:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let utc = FixedOffset::east_opt(0).unwrap();
    let outcome = execute_in_tz(dir.path(), &StatsCli::default(), now, &utc);
    let CliOutcome::Applied(val) = outcome else {
        panic!("expected Applied while store lock is held: {outcome:?}");
    };
    assert_eq!(val["stats"]["totalThreads"], 1);
    store.close().unwrap();
}
