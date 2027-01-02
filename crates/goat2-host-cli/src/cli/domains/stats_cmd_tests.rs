use std::time::Duration;

use chrono::FixedOffset;
use goat2_contracts::{CardFile, LogEvent, LogLine, ThreadCard, ThreadId};
use goat2_thread_store::{ColdPolicy, Store, StoreOptions};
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
fn multi_day_single_thread_log_preserves_history_before_and_after_cold_compaction() {
    let dir = tempfile::tempdir().unwrap();
    let tid = ThreadId::new("t-long");
    let opts = StoreOptions {
        fsync: false,
        ..Default::default()
    };

    // Create a real Store thread, then append real flattened LogLines across 3 days and 2 ISO weeks.
    let (store, _) = Store::open(dir.path(), opts.clone()).unwrap();
    let created = make_thread_created("Multi-day thread", "claude-opus-4-6");
    let card = store
        .create_thread(Some(tid.clone()), created.clone())
        .unwrap();
    let epoch = card.epoch.clone();
    store.close().unwrap();

    let log_path = dir.path().join("threads/t-long/goat.jsonl");
    let header = json!({"v": 1, "epoch": epoch.as_str()}).to_string();
    let mut lines = vec![header];
    let mk_finished = |seq: u64, at: &str, run_id: &str, last_used: u64| {
        let event: LogEvent = serde_json::from_value(json!({
            "type": "run.finished",
            "runId": run_id,
            "outcome": "completed",
            "tokenUsage": {"usedTokens": 10_000, "lastUsedTokens": last_used}
        }))
        .unwrap();
        serde_json::to_string(&LogLine::new(seq, at, event)).unwrap()
    };
    let mk_started = |seq: u64, at: &str, run_id: &str| {
        let event: LogEvent = serde_json::from_value(json!({
            "type": "run.started",
            "runId": run_id,
            "inputIds": [],
            "generation": 1,
            "engineRef": null
        }))
        .unwrap();
        serde_json::to_string(&LogLine::new(seq, at, event)).unwrap()
    };
    lines.push(
        serde_json::to_string(&LogLine::new(
            1,
            "2026-12-22T09:00:00Z",
            LogEvent::ThreadCreated(Box::new(created)),
        ))
        .unwrap(),
    );
    lines.push(mk_started(2, "2026-12-22T14:00:00Z", "r1"));
    lines.push(mk_finished(3, "2026-12-22T14:00:10Z", "r1", 400));
    lines.push(mk_started(4, "2026-12-29T14:00:00Z", "r2"));
    lines.push(mk_finished(5, "2026-12-29T14:00:10Z", "r2", 500));
    lines.push(mk_started(6, "2027-01-02T14:00:00Z", "r3"));
    lines.push(mk_finished(7, "2027-01-02T14:00:10Z", "r3", 600));
    std::fs::write(&log_path, format!("{}\n", lines.join("\n"))).unwrap();

    // Reopen via Store::open_reindexing so cards.sqlite + card.json reflect the real log.
    let (store, _) = Store::open_reindexing(dir.path(), opts).unwrap();
    // Append one real checkpoint-triggering finished run so cold compaction has a checkpoint to seal.
    let extra_start: LogEvent = serde_json::from_value(json!({
        "type": "run.started",
        "runId": "r4",
        "inputIds": [],
        "generation": 1,
        "engineRef": null
    }))
    .unwrap();
    let extra_finish: LogEvent = serde_json::from_value(json!({
        "type": "run.finished",
        "runId": "r4",
        "outcome": "completed",
        "tokenUsage": {"usedTokens": 12_000, "lastUsedTokens": 700}
    }))
    .unwrap();
    store.append(&tid, vec![extra_start, extra_finish]).unwrap();

    let now = DateTime::parse_from_rfc3339("2027-01-02T15:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let utc = FixedOffset::east_opt(0).unwrap();
    let cmd = StatsCli {
        days: 14,
        ..Default::default()
    };

    // Before cold compaction: all 3 historical days + 2 ISO-Monday weeks are present (and per-run
    // lastUsedTokens are summed without double-counting cumulative usedTokens).
    let CliOutcome::Applied(before) = execute_in_tz(dir.path(), &cmd, now, &utc) else {
        panic!("expected Applied before compaction");
    };
    assert_eq!(before["stats"]["totalThreads"], 1);
    assert_eq!(before["stats"]["totalEvents"], 4);
    assert_eq!(before["stats"]["totalTokens"], 2200);
    assert!(before["stats"]["heatmap"]["activeDays"].as_u64().unwrap() >= 3);
    assert_eq!(before["stats"]["streaks"]["currentWeeks"], 2);
    assert_eq!(before["stats"]["rhythm"]["peakHour"], 14);
    let before_days = before["stats"]["heatmap"]["activeDays"].clone();
    let before_weeks = before["stats"]["streaks"]["currentWeeks"].clone();

    // Seal older history into goat.<first>-<last>.jsonl.zst via real Store::compact_cold_thread.
    let report = store
        .compact_cold_thread(
            &tid,
            &ColdPolicy {
                min_idle: Duration::ZERO,
                archived_min_idle: Duration::ZERO,
                seal_min_log_bytes: 1,
            },
        )
        .unwrap();
    assert!(
        report.log_sealed,
        "expected cold compaction to seal zstd segment: {report:?}"
    );
    let has_zst = std::fs::read_dir(dir.path().join("threads/t-long"))
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().ends_with(".jsonl.zst"));
    assert!(has_zst, "expected sealed .jsonl.zst segment on disk");
    store.close().unwrap();

    // After cold compaction: epoch changed, cache invalidated, and ALL sealed multi-day history survives!
    let CliOutcome::Applied(after) = execute_in_tz(dir.path(), &cmd, now, &utc) else {
        panic!("expected Applied after compaction");
    };
    assert_eq!(after["cacheHit"], false);
    assert_ne!(after["epoch"], before["epoch"]);
    assert_eq!(after["stats"]["totalEvents"], 4);
    assert_eq!(after["stats"]["totalTokens"], 2200);
    assert_eq!(after["stats"]["heatmap"]["activeDays"], before_days);
    assert_eq!(after["stats"]["streaks"]["currentWeeks"], before_weeks);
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
