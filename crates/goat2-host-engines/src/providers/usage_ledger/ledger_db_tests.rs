//! Tests for the SQLite-backed usage ledger (PERF-P1-02): parity with the in-memory ledger, the legacy
//! cursor file import and checkpoint, recovery, and concurrency.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use tempfile::TempDir;

use super::UsageLedger;
use super::archive::dedup_evicted;
use super::cursor::{CursorStore, FileCursor};
use super::ledger_db::{LedgerDb, Placement, db_path_for, write_cursor};
use super::ledger_db_query::{Grouping, visit_deduped};
use super::types::{TokenCounts, UsageEvent, UsageLedgerConfig, UsageProvider, UsageWindow};

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-01T12:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn ts(offset_secs: i64) -> String {
    (now() - Duration::seconds(offset_secs)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn claude_path(home: &Path, f: usize) -> PathBuf {
    home.join(".claude/projects")
        .join(format!("p{}", f % 7))
        .join(format!("sess-{f:04}.jsonl"))
}

fn codex_path(home: &Path, f: usize) -> PathBuf {
    home.join(".codex/sessions/2026/11")
        .join(format!("rollout-{f:04}.jsonl"))
}

/// Claude lines for file `f`, events `from..to`. Every fifth file resumes the previous one (its first
/// three message ids again, with more output), every seventh starts with a model-less line, and every
/// event streams as two lines with the same id.
fn claude_lines(f: usize, from: usize, to: usize) -> String {
    let mut out = String::new();
    for e in from..to {
        let (mid, rid, extra) = if f % 5 == 1 && e < 3 {
            (format!("m{}-{e}", f - 1), format!("r{}-{e}", f - 1), 7)
        } else {
            (format!("m{f}-{e}"), format!("r{f}-{e}"), 0)
        };
        let model = if f.is_multiple_of(7) && e == 0 {
            String::new()
        } else {
            format!(
                r#""model":"{}","#,
                ["claude-sonnet-4-6", "claude-opus-4-6"][(f + e) % 2]
            )
        };
        let t = ts(((f * 977 + e * 3_301) % (110 * 86_400)) as i64);
        for (block, out_tok) in [(0, 10 + e), (1, 40 + e + extra)] {
            let cost = if block == 1 && e % 4 == 0 {
                format!(r#""costUSD":0.{:03}1,"#, (f + e) % 997)
            } else {
                String::new()
            };
            let _ = writeln!(
                out,
                r#"{{"type":"assistant","sessionId":"s{f}","requestId":"{rid}",{cost}"timestamp":"{t}","message":{{"id":"{mid}",{model}"role":"assistant","usage":{{"input_tokens":{},"cache_read_input_tokens":{},"cache_creation_input_tokens":{},"output_tokens":{out_tok}}}}}}}"#,
                100 + f,
                1_000 + e * 13,
                (f * 31) % 500
            );
        }
    }
    out
}

fn codex_lines(f: usize, events: usize) -> String {
    let mut out = format!(
        "{{\"type\":\"turn_context\",\"timestamp\":\"{}\",\"payload\":{{\"model\":\"gpt-5.4\"}}}}\n",
        ts(f as i64 * 600)
    );
    for e in 0..events {
        let (i, o) = (300 + e * 7, 20 + f);
        let _ = writeln!(
            out,
            "{{\"type\":\"event_msg\",\"timestamp\":\"{}\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"input_tokens\":{i},\"cached_input_tokens\":{},\"output_tokens\":{o},\"reasoning_output_tokens\":3,\"total_tokens\":{}}}}}}}}}",
            ts((f * 600 + e * 61) as i64),
            i / 3,
            i + o
        );
    }
    out
}

fn write_file(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

fn append(path: &Path, body: &str) {
    use std::io::Write;
    let mut f = fs::OpenOptions::new().append(true).open(path).unwrap();
    f.write_all(body.as_bytes()).unwrap();
}

fn fixture(home: &Path, claude: usize, codex: usize, per_file: usize) {
    for f in 0..claude {
        write_file(&claude_path(home, f), &claude_lines(f, 0, per_file));
    }
    for f in 0..codex {
        write_file(&codex_path(home, f), &codex_lines(f, per_file));
    }
}

fn config(home: &Path, data: Option<&Path>) -> UsageLedgerConfig {
    let mut cfg = UsageLedgerConfig::new(home, data.map(Path::to_path_buf));
    // Historical parity tests use fixed 2026-12-01 fixtures and assert raw_events() == InMemory;
    // dedicated retention tests opt into `raw_event_retention_days = Some(90)` explicitly.
    cfg.raw_event_retention_days = None;
    cfg
}

fn assert_same(mem: &UsageLedger, db: &UsageLedger, step: &str) {
    let n = now();
    assert_eq!(
        mem.snapshot_at(n),
        db.snapshot_at(n),
        "snapshot differs after {step}"
    );
    let start = n - Duration::hours(9);
    assert_eq!(
        mem.snapshot_at_with_day_start(n, start),
        db.snapshot_at_with_day_start(n, start),
        "day-start snapshot differs after {step}"
    );
    for window in [UsageWindow::Today, UsageWindow::Week7d, UsageWindow::All] {
        assert_eq!(
            mem.bucket_at(window, n),
            db.bucket_at(window, n),
            "{window:?} after {step}"
        );
    }
    let raw_mem: Vec<UsageEvent> = mem.raw_events().cloned().collect();
    let raw_db: Vec<UsageEvent> = db.raw_events().cloned().collect();
    assert_eq!(raw_mem, raw_db, "raw events differ after {step}");
    assert_eq!(
        mem.events(),
        db.events(),
        "deduplicated events differ after {step}"
    );
    assert_eq!(
        mem.cursor_store().archived_files.len(),
        db.cursor_store().archived_files.len(),
        "archive differs after {step}"
    );
}

fn resident_events(ledger: &UsageLedger) -> usize {
    let store = ledger.cursor_store();
    store
        .files
        .values()
        .chain(store.archived_files.iter())
        .map(|c| c.events.len())
        .sum()
}

#[test]
fn sqlite_ledger_matches_the_in_memory_ledger_through_appends_deletions_and_eviction() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    fixture(&home, 300, 12, 6);

    let mut mem = UsageLedger::in_memory(config(&home, None));
    let mut db = UsageLedger::open(config(&home, Some(&data)));
    assert!(db.uses_database());

    mem.scan().unwrap();
    db.scan().unwrap();
    assert_eq!(
        resident_events(&db),
        0,
        "a database ledger keeps no events after a scan"
    );
    assert_same(&mem, &db, "first scan");

    // Appends (new lines, a growing streamed message) and a brand-new file.
    for f in [3, 10, 11, 299] {
        append(&claude_path(&home, f), &claude_lines(f, 6, 9));
    }
    write_file(&codex_path(&home, 50), &codex_lines(50, 4));
    mem.scan().unwrap();
    db.scan().unwrap();
    assert_same(&mem, &db, "appends");

    // A reopened database ledger serves the same history.
    let mut db = UsageLedger::open(config(&home, Some(&data)));
    assert_same(&mem, &db, "reopen");

    // Delete 280 files: they are archived and 24 of them evicted into the rollup, with resumed
    // transcripts split between deleted and kept files.
    for f in 20..300 {
        fs::remove_file(claude_path(&home, f)).unwrap();
    }
    mem.scan().unwrap();
    db.scan().unwrap();
    assert!(mem.cursor_store().archived_files.len() > 200);
    assert_eq!(resident_events(&db), 0);
    assert_same(&mem, &db, "deletion and eviction");

    // More deletions fold an existing rollup again.
    for f in 10..20 {
        fs::remove_file(claude_path(&home, f)).unwrap();
    }
    mem.scan().unwrap();
    db.scan().unwrap();
    assert_same(&mem, &db, "second eviction");

    // Direct events join stored dedup groups or stand alone.
    for ledger in [&mut mem, &mut db] {
        let mut keyed = ledger.events()[0].clone().into_owned();
        keyed.tokens.output_tokens += 1_000;
        if keyed.dedup_key.is_none() {
            keyed.dedup_key = Some("direct-only".to_owned());
        }
        ledger.record_event(keyed);
        ledger.record_event(UsageEvent {
            provider: UsageProvider::Other,
            model: "direct-model".to_owned(),
            session_id: "direct".to_owned(),
            dedup_key: None,
            timestamp: Some(now()),
            tokens: TokenCounts {
                input_tokens: 5,
                ..TokenCounts::default()
            },
            reported_cost_usd: Some(0.25),
            accepted: true,
            credential_header_id: None,
        });
    }
    assert_same(&mem, &db, "direct events");
}

fn event(
    provider: UsageProvider,
    key: Option<&str>,
    model: &str,
    out: u64,
    ts_secs: i64,
) -> UsageEvent {
    UsageEvent {
        provider,
        model: model.to_owned(),
        session_id: format!("s-{out}"),
        dedup_key: key.map(str::to_owned),
        timestamp: DateTime::from_timestamp(ts_secs, 123_456_789),
        tokens: TokenCounts {
            input_tokens: out * 3,
            cache_read_tokens: u64::MAX - out,
            cache_write_tokens: 1,
            cache_write_5m_tokens: out.is_multiple_of(2).then_some(out),
            cache_write_1h_tokens: None,
            output_tokens: out,
            reasoning_tokens: 0,
        },
        reported_cost_usd: out.is_multiple_of(3).then_some(out as f64 / 7.0),
        accepted: true,
        credential_header_id: None,
    }
}

/// Archive compaction merges evicted events by dedup key alone (across providers) and skips keys
/// still held by survivors; the SQL path must do exactly what `dedup_evicted` does.
#[test]
fn evicted_events_dedup_by_key_alone_like_the_in_memory_compaction() {
    let tmp = TempDir::new().unwrap();
    let (db, _) = LedgerDb::open(&tmp.path().join("usage-ledger-cursor.json")).unwrap();
    let conn = db.connection();
    let evicted_a = vec![
        event(UsageProvider::Claude, Some("k1"), "unknown", 5, 100),
        event(UsageProvider::Codex, None, "gpt", 6, 101),
        event(UsageProvider::Claude, Some("kept"), "m", 7, 102),
    ];
    let evicted_b = vec![
        event(UsageProvider::Gemini, Some("k1"), "gemini-pro", 9, 90),
        event(UsageProvider::Claude, Some("k2"), "m2", 3, 103),
        event(UsageProvider::Claude, Some("k2"), "m3", 4, 99),
    ];
    let survivor = vec![event(UsageProvider::Pi, Some("kept"), "x", 1, 1)];
    let mut ids = Vec::new();
    for (ord, events) in [&evicted_a, &evicted_b, &survivor].into_iter().enumerate() {
        let mut cursor = FileCursor {
            events: events.clone(),
            ..FileCursor::default()
        };
        write_cursor(conn, Placement::Archived(ord), &mut cursor, true).unwrap();
        ids.push(cursor.slot.id.unwrap());
    }
    super::ledger_db::fill_id_table(conn, "usage_kept", &ids[2..]).unwrap();
    let mut from_sql = Vec::new();
    visit_deduped(
        conn,
        Some(&ids[..2]),
        &[],
        Grouping::KeyOnly,
        true,
        &mut |ev| from_sql.push(ev.clone()),
    )
    .unwrap();
    let mut all = evicted_a.clone();
    all.extend(evicted_b.clone());
    let expected = dedup_evicted(all, |key| key == "kept");
    assert_eq!(from_sql, expected);
    assert_eq!(
        from_sql[0].model, "gemini-pro",
        "first non-unknown model wins across providers"
    );
}

fn legacy_path(data: &Path) -> PathBuf {
    data.join("usage-ledger-cursor.json")
}

#[test]
fn legacy_cursor_file_import_is_lossless_idempotent_and_bom_tolerant() {
    for bom in [false, true] {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().join("home");
        let data = tmp.path().join("data");
        fixture(&home, 40, 5, 5);
        let mut mem = UsageLedger::in_memory(config(&home, None));
        mem.scan().unwrap();
        for f in 30..40 {
            fs::remove_file(claude_path(&home, f)).unwrap();
        }
        mem.scan().unwrap();
        // The cursor file an older build wrote.
        let mut legacy = serde_json::to_vec(mem.cursor_store()).unwrap();
        if bom {
            legacy.splice(0..0, [0xEF, 0xBB, 0xBF]);
        }
        fs::create_dir_all(&data).unwrap();
        fs::write(legacy_path(&data), &legacy).unwrap();
        // With every source log gone, the history can only come from the import.
        fs::remove_dir_all(&home).unwrap();

        let db = UsageLedger::open(config(&home, Some(&data)));
        assert!(db.uses_database());
        assert_eq!(mem.snapshot_at(now()), db.snapshot_at(now()), "bom={bom}");
        let raw_mem: Vec<UsageEvent> = mem.raw_events().cloned().collect();
        let raw_db: Vec<UsageEvent> = db.raw_events().cloned().collect();
        assert_eq!(raw_mem, raw_db);
        drop(db);

        let db = UsageLedger::open(config(&home, Some(&data)));
        assert_eq!(
            mem.snapshot_at(now()),
            db.snapshot_at(now()),
            "reopen imports nothing twice"
        );
        let rows: i64 = rusqlite::Connection::open(db_path_for(&legacy_path(&data)))
            .unwrap()
            .query_row("SELECT COUNT(*) FROM cursors", [], |r| r.get(0))
            .unwrap();
        let store = mem.cursor_store();
        assert_eq!(
            rows as usize,
            store.files.len() + store.archived_files.len()
        );
        assert!(
            !legacy_path(&data).exists(),
            "stale migrated legacy cursor file should be unlinked by default"
        );
    }
}

#[test]
fn checkpoint_export_matches_the_legacy_format_and_an_older_builds_rewrite_is_imported() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    fixture(&home, 30, 4, 4);
    let mut mem = UsageLedger::in_memory(config(&home, None));
    let mut db = UsageLedger::open(config(&home, Some(&data)));
    mem.scan().unwrap();
    db.scan().unwrap();
    assert!(
        !legacy_path(&data).exists(),
        "no archive change, no checkpoint yet"
    );

    // By default (without explicit opt-in), archive_changed must NOT write the legacy JSON file.
    for f in 0..6 {
        fs::remove_file(claude_path(&home, f)).unwrap();
    }
    mem.scan().unwrap();
    db.scan().unwrap();
    assert!(
        !legacy_path(&data).exists(),
        "archive_changed must not rewrite usage-ledger-cursor.json by default"
    );
    assert_eq!(mem.snapshot_at(now()), db.snapshot_at(now()));

    // With explicit legacy export opt-in enabled, archive_changed writes byte-identical JSON.
    db.set_legacy_checkpoint_export(true);
    for f in 6..12 {
        fs::remove_file(claude_path(&home, f)).unwrap();
    }
    mem.scan().unwrap();
    db.scan().unwrap();
    assert_eq!(
        fs::read(legacy_path(&data)).unwrap(),
        serde_json::to_vec(mem.cursor_store()).unwrap()
    );
    assert_eq!(
        CursorStore::load(&legacy_path(&data)).files.len(),
        mem.cursor_store().files.len()
    );
    drop(db);

    // An older build (rollback) scans a new session and rewrites the cursor file.
    write_file(&claude_path(&home, 77), &claude_lines(77, 0, 3));
    let mut old_build = UsageLedger::in_memory(config(&home, None));
    let mut old_store = CursorStore::load(&legacy_path(&data));
    super::scanner::scan_all_with_pricing(&old_build.config, &mut old_store, None);
    old_store.save_atomic(&legacy_path(&data)).unwrap();
    old_build.store = old_store;
    mem.scan().unwrap();

    let db = UsageLedger::open(config(&home, Some(&data)));
    assert_eq!(old_build.snapshot_at(now()), db.snapshot_at(now()));
    assert_eq!(mem.snapshot_at(now()), db.snapshot_at(now()));
    assert!(
        !legacy_path(&data).exists(),
        "re-imported legacy checkpoint is unlinked after verified SQLite commit"
    );
}

#[test]
fn a_corrupt_database_is_kept_aside_and_rebuilt() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    fixture(&home, 10, 3, 4);
    let mut mem = UsageLedger::in_memory(config(&home, None));
    mem.scan().unwrap();
    let mut db = UsageLedger::open(config(&home, Some(&data)));
    db.scan().unwrap();
    drop(db);
    let db_path = db_path_for(&legacy_path(&data));
    let garbage = b"definitely not an sqlite database, just bytes".repeat(200);
    fs::write(&db_path, &garbage).unwrap();

    let mut db = UsageLedger::open(config(&home, Some(&data)));
    assert!(db.uses_database());
    let kept: Vec<_> = fs::read_dir(&data)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
        .collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(
        fs::read(kept[0].path()).unwrap(),
        garbage,
        "the corrupt file is kept intact"
    );
    db.scan().unwrap();
    assert_eq!(mem.snapshot_at(now()), db.snapshot_at(now()));
}

/// Opens the database of `data` directly and says whether that open ran `PRAGMA quick_check`.
fn open_direct(data: &Path) -> (LedgerDb, bool) {
    let (db, _) = LedgerDb::open(&legacy_path(data)).unwrap();
    let checked = db.integrity_checked_on_open();
    (db, checked)
}

/// After a crash the next open is checked; its close clears the crashed holder and keeps the database
/// dirty, so one more open is checked; after that a reopen skips the check again.
fn assert_recovers_after_crash(data: &Path, why: &str) {
    assert!(open_direct(data).1, "{why}");
    assert!(
        open_direct(data).1,
        "{why}: the close after a crash keeps the database dirty once"
    );
    assert!(!open_direct(data).1, "{why}: clean again");
}

#[test]
fn quick_check_runs_only_on_a_dirty_or_stale_open() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");

    let (db, checked) = open_direct(&data);
    assert!(checked, "a new database is checked");
    drop(db);
    let (db, checked) = open_direct(&data);
    assert!(!checked, "a reopen after a clean close skips the check");

    // A host that never closed (crash, kill) leaves the database dirty.
    db.simulate_crash();
    assert_recovers_after_crash(&data, "a reopen after an unclean exit is checked");

    // A clean database whose last check is older than a week is checked again (slow disk damage).
    let (db, checked) = open_direct(&data);
    assert!(!checked);
    let stale = now_secs_for_test() - 8 * 24 * 60 * 60;
    db.connection()
        .execute(
            "UPDATE meta SET value = ?1 WHERE key = 'quick_check_at'",
            [stale.to_string()],
        )
        .unwrap();
    drop(db);
    let (db, checked) = open_direct(&data);
    assert!(checked, "a week-old check runs again");
    drop(db);
    let (_db, checked) = open_direct(&data);
    assert!(!checked);
}

#[test]
fn a_close_while_another_connection_is_open_leaves_the_database_dirty() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    drop(open_direct(&data).0);

    // The earlier connection closes first; the later one then crashes.
    let (first, checked) = open_direct(&data);
    assert!(!checked);
    let (second, checked) = open_direct(&data);
    assert!(
        checked,
        "the first connection is still open, so the database is in use"
    );
    drop(first);
    second.simulate_crash();
    assert_recovers_after_crash(&data, "the second connection never closed");

    // The later connection closes first; the earlier one then crashes.
    let (first, _) = open_direct(&data);
    let (second, _) = open_direct(&data);
    drop(second);
    first.simulate_crash();
    assert_recovers_after_crash(&data, "the first connection never closed");

    // One connection crashes while another is open; the survivor then closes last and cleanly: that
    // close clears the crashed holder and keeps the database dirty, so one checked open follows.
    let (first, _) = open_direct(&data);
    let (second, _) = open_direct(&data);
    first.simulate_crash();
    drop(second);
    assert!(
        open_direct(&data).1,
        "a connection crashed before the last clean close"
    );
    assert!(!open_direct(&data).1);
}

#[test]
fn an_open_waits_out_a_brief_exclusive_lock_instead_of_running_read_only() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    drop(open_direct(&data).0);
    let db_path = db_path_for(&legacy_path(&data));
    let lock_path = PathBuf::from(format!("{}.lock", db_path.display()));
    let holder = fs::OpenOptions::new().write(true).open(&lock_path).unwrap();
    holder.try_lock().unwrap();
    let release = std::thread::spawn(move || {
        // discipline-allow: test-fixed-sleep the sleep is the lock hold under test (no child output is read after it); the open waits up to LOCK_WAIT (1 s), over 6x the hold
        std::thread::sleep(std::time::Duration::from_millis(150));
        holder.unlock().unwrap();
    });
    let opened = LedgerDb::open(&legacy_path(&data));
    release.join().unwrap();
    assert!(opened.is_ok(), "{:?}", opened.err());
}

fn now_secs_for_test() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[test]
fn an_archive_change_commits_only_with_its_checkpoint() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    fixture(&home, 6, 1, 3);
    let mut mem = UsageLedger::in_memory(config(&home, None));
    mem.scan().unwrap();
    let mut db = UsageLedger::open(config(&home, Some(&data)));
    db.set_legacy_checkpoint_export(true);
    db.scan().unwrap();
    let before = db.snapshot_at(now());
    // When legacy export is opted in, a blocker at legacy_path prevents commit until removed.
    fs::create_dir_all(legacy_path(&data).join("blocker")).unwrap();
    fs::remove_file(claude_path(&home, 2)).unwrap();
    assert!(
        db.scan().is_err(),
        "the archive change must not commit without a checkpoint when legacy export is enabled"
    );
    assert_eq!(
        db.cursor_store().archived_files.len(),
        0,
        "state reloaded from the database"
    );
    assert!(db.snapshot_at(now()) == before, "nothing changed");
    drop(db);
    let archived: i64 = rusqlite::Connection::open(db_path_for(&legacy_path(&data)))
        .unwrap()
        .query_row("SELECT COUNT(*) FROM cursors WHERE active = 0", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(archived, 0, "nothing was committed");
    // Once the checkpoint can be written the archive change commits with it.
    fs::remove_dir_all(legacy_path(&data)).unwrap();
    let mut db = UsageLedger::open(config(&home, Some(&data)));
    db.set_legacy_checkpoint_export(true);
    db.scan().unwrap();
    assert_eq!(db.cursor_store().archived_files.len(), 1);
    mem.scan().unwrap();
    assert!(
        db.snapshot_at(now()) == mem.snapshot_at(now()),
        "the deleted log's usage is kept exactly as the in-memory ledger keeps it"
    );
    assert_eq!(
        db.snapshot_at(now()).all.totals.total_tokens,
        before.all.totals.total_tokens
    );
    let checkpoint = CursorStore::load(&legacy_path(&data));
    assert_eq!(checkpoint.archived_files.len(), 1);
    assert_eq!(
        checkpoint.archived_files[0].events.len(),
        3,
        "the checkpoint holds its events"
    );
}

#[test]
fn scan_without_save_then_reopen_keeps_the_scan() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    fixture(&home, 4, 1, 3);
    let mut db = UsageLedger::open(config(&home, Some(&data)));
    let stats = db.scan_without_save();
    assert!(stats.events_added > 0);
    db.save_cursor().unwrap();
    let snap = db.snapshot_at(now());
    drop(db);
    let reopened = UsageLedger::open(config(&home, Some(&data)));
    assert_eq!(reopened.snapshot_at(now()), snap);
}

#[cfg(unix)]
#[test]
fn a_read_only_ledger_keeps_its_scans_and_the_next_open_uses_the_database() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    fixture(&home, 4, 1, 3);
    fs::create_dir_all(&data).unwrap();
    let link = db_path_for(&legacy_path(&data));
    std::os::unix::fs::symlink(tmp.path().join("elsewhere"), &link).unwrap();
    // The legacy file is a symlink too: read-only mode never reads through it.
    let secret = tmp.path().join("not-a-cursor-file.json");
    fs::write(&secret, br#"{"version":3,"files":{"x":{"events":[]}}}"#).unwrap();
    std::os::unix::fs::symlink(&secret, legacy_path(&data)).unwrap();

    let mut ledger = UsageLedger::open(config(&home, Some(&data)));
    assert!(ledger.is_read_only());
    assert!(
        ledger.cursor_store().files.is_empty(),
        "the symlinked cursor file is not read"
    );
    ledger.scan().unwrap();
    assert!(ledger.is_read_only());
    // Its scans exist only in memory: it stays read-only (and resident) even once the database is
    // usable, because switching could drop scans of logs deleted meanwhile. A new open uses it.
    fs::remove_file(&link).unwrap();
    fs::remove_file(claude_path(&home, 0)).unwrap();
    ledger.scan().unwrap();
    assert!(ledger.is_read_only());
    let mut mem = UsageLedger::in_memory(config(&home, None));
    write_file(&claude_path(&home, 0), &claude_lines(0, 0, 3));
    mem.scan().unwrap();
    fs::remove_file(claude_path(&home, 0)).unwrap();
    mem.scan().unwrap();
    assert!(
        ledger.snapshot_at(now()) == mem.snapshot_at(now()),
        "the deleted log's usage is kept"
    );
    assert!(UsageLedger::open(config(&home, Some(&data))).uses_database());
}

#[cfg(unix)]
#[test]
fn a_symlinked_database_runs_read_only_and_writes_nothing() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    fixture(&home, 5, 2, 3);
    fs::create_dir_all(&data).unwrap();
    let target = tmp.path().join("elsewhere.sqlite3");
    std::os::unix::fs::symlink(&target, db_path_for(&legacy_path(&data))).unwrap();

    let mut ledger = UsageLedger::open(config(&home, Some(&data)));
    assert!(!ledger.uses_database());
    assert!(ledger.is_read_only());
    ledger.scan().unwrap();
    assert!(ledger.snapshot_at(now()).all.totals.event_count > 0);
    assert!(!target.exists(), "never writes through the link");
    assert!(
        !legacy_path(&data).exists(),
        "read-only mode writes no cursor file"
    );
}

/// Real folder `<tmp>/private` with the link `<tmp>/var` to it, as macOS `/var -> /private/var`.
#[cfg(unix)]
fn symlinked_ancestor(tmp: &Path) -> (PathBuf, PathBuf) {
    let real = tmp.join("private");
    fs::create_dir_all(&real).unwrap();
    let link = tmp.join("var");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    (real, link)
}

/// macOS post-merge (2026-12-08): every temp dir sits below `/var -> /private/var`, and SQLite's
/// no-follow open refused a ledger anywhere below it, so the ledger ran read-only. The data dir's path
/// resolves once; the database and its sidecars stay under the no-symlink checks.
#[cfg(unix)]
#[test]
fn a_ledger_below_a_symlinked_ancestor_uses_the_database() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    fixture(&home, 4, 1, 3);
    let (real, link) = symlinked_ancestor(tmp.path());
    let data = link.join("goat").join("data");

    let mut ledger = UsageLedger::open(config(&home, Some(&data)));
    assert!(ledger.uses_database());
    ledger.scan().unwrap();
    let snap = ledger.snapshot_at(now());
    assert!(snap.all.totals.event_count > 0);
    let real_db = db_path_for(&legacy_path(&real.join("goat").join("data")));
    assert!(real_db.is_file(), "the database lives in the real folder");
    drop(ledger);

    let reopened = UsageLedger::open(config(&home, Some(&data)));
    assert!(reopened.uses_database());
    assert_eq!(reopened.snapshot_at(now()), snap);
}

#[cfg(unix)]
#[test]
fn a_symlinked_database_or_sidecar_below_a_symlinked_ancestor_is_refused() {
    for suffix in ["", "-wal", "-shm", ".lock"] {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().join("home");
        fixture(&home, 2, 1, 3);
        let (_real, link) = symlinked_ancestor(tmp.path());
        let data = link.join("data");
        fs::create_dir_all(&data).unwrap();
        let target = tmp.path().join("elsewhere");
        let mut file = db_path_for(&legacy_path(&data)).into_os_string();
        file.push(suffix);
        std::os::unix::fs::symlink(&target, &file).unwrap();

        let mut ledger = UsageLedger::open(config(&home, Some(&data)));
        assert!(!ledger.uses_database(), "{suffix:?} link is refused");
        assert!(ledger.is_read_only(), "{suffix:?}");
        ledger.scan().unwrap();
        assert!(
            !target.exists(),
            "{suffix:?}: never writes through the link"
        );
    }
}

#[test]
fn concurrent_connections_append_and_query_without_double_counting() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    fixture(&home, 8, 2, 3);
    let mut writer = UsageLedger::open(config(&home, Some(&data)));
    let mut reader = UsageLedger::open(config(&home, Some(&data)));
    writer.scan().unwrap();

    let home_w = home.clone();
    let handle = std::thread::spawn(move || {
        for round in 0..15 {
            append(
                &claude_path(&home_w, round % 8),
                &claude_lines(round % 8, 10 + round, 11 + round),
            );
            write_file(
                &codex_path(&home_w, 100 + round),
                &codex_lines(100 + round, 2),
            );
            writer.scan().unwrap();
        }
        writer
    });
    let mut last = 0;
    for _ in 0..40 {
        let snap = reader.try_snapshot_local().expect("concurrent snapshot");
        assert!(
            snap.all.totals.event_count >= last,
            "history never goes backwards"
        );
        last = snap.all.totals.event_count;
    }
    let writer = handle.join().unwrap();
    // The reader's metadata is stale: its scan reloads it first and adds nothing twice.
    reader.scan().unwrap();
    let mut mem = UsageLedger::in_memory(config(&home, None));
    mem.scan().unwrap();
    assert_eq!(writer.snapshot_at(now()), reader.snapshot_at(now()));
    assert_eq!(mem.snapshot_at(now()), reader.snapshot_at(now()));
}

#[test]
fn fifty_thousand_events_keep_nothing_resident_and_total_like_the_in_memory_ledger() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    // 250 Claude files x 100 events x 2 streamed lines and 50 Codex files x 500 events: 50,000 events.
    fixture(&home, 250, 0, 100);
    for f in 0..50 {
        write_file(&codex_path(&home, f), &codex_lines(f, 500));
    }
    let mut mem = UsageLedger::in_memory(config(&home, None));
    let mut db = UsageLedger::open(config(&home, Some(&data)));
    mem.scan().unwrap();
    db.scan().unwrap();
    assert_eq!(mem.raw_events().count(), 50_000);
    assert_eq!(resident_events(&db), 0);
    let n = now();
    assert_eq!(mem.snapshot_at(n), db.snapshot_at(n));
    assert_eq!(
        resident_events(&db),
        0,
        "a snapshot loads nothing into the store"
    );
}

#[test]
fn incremental_scan_skips_unchanged_historical_dated_dirs_and_detects_new_files() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    let old_dir = home.join(".codex/sessions/2025/05/10");
    let today = chrono::Utc::now().date_naive();
    let today_dir = home.join(format!(
        ".codex/sessions/{:04}/{:02}/{:02}",
        today.format("%Y"),
        today.format("%m"),
        today.format("%d")
    ));
    write_file(&old_dir.join("rollout-old.jsonl"), &codex_lines(1, 3));
    write_file(&today_dir.join("rollout-today.jsonl"), &codex_lines(2, 2));

    let mut ledger = UsageLedger::open(config(&home, Some(&data)));
    let first = ledger.scan().unwrap();
    assert_eq!(first.events_added, 5);

    // Incremental scan skips the unchanged historical `2025/05/10` dir without pruning its cursor.
    let second = ledger.scan_incremental().unwrap();
    assert_eq!(second.files_pruned, 0);
    assert_eq!(second.files_skipped_unchanged, 2);
    assert_eq!(ledger.snapshot_at(now()).all.totals.event_count, 5);

    // Appending in-place to an existing file in the old `2025/05/10` dir does NOT change the dir's
    // mtime, yet `scan_incremental` still stats known files and picks up the resumed session!
    append(&old_dir.join("rollout-old.jsonl"), &codex_lines(5, 2));
    let third_a = ledger.scan_incremental().unwrap();
    assert_eq!(third_a.files_pruned, 0);
    assert_eq!(ledger.snapshot_at(now()).all.totals.event_count, 7);

    // Appending to today's file is picked up immediately by incremental scan.
    append(&today_dir.join("rollout-today.jsonl"), &codex_lines(3, 1));
    let third = ledger.scan_incremental().unwrap();
    assert_eq!(third.files_pruned, 0);
    assert_eq!(ledger.snapshot_at(now()).all.totals.event_count, 8);

    // Adding a brand-new file in the old dir updates the dir's mtime, so incremental scan catches it.
    let before_dir_mtime = fs::metadata(&old_dir).unwrap().modified().unwrap();
    write_file(&old_dir.join("rollout-old-new.jsonl"), &codex_lines(4, 2));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while fs::metadata(&old_dir).unwrap().modified().unwrap() == before_dir_mtime
        && std::time::Instant::now() < deadline
    {
        let marker = old_dir.join(".mtime-bump");
        let _ = fs::write(&marker, b"");
        let _ = fs::remove_file(&marker);
        std::thread::yield_now();
    }
    let fourth = ledger.scan_incremental().unwrap();
    assert_eq!(fourth.files_pruned, 0);
    assert_eq!(ledger.snapshot_at(now()).all.totals.event_count, 10);

    // Replacing a historical file with a symlink pointing outside the provider root MUST NOT
    // follow the symlink on incremental scan (even if dir mtime matches).
    #[cfg(unix)]
    {
        let outside = tmp.path().join("outside-secret.jsonl");
        write_file(&outside, &codex_lines(99, 5));
        let old_file = old_dir.join("rollout-old.jsonl");
        fs::remove_file(&old_file).unwrap();
        std::os::unix::fs::symlink(&outside, &old_file).unwrap();
        let fifth = ledger.scan_incremental().unwrap();
        assert_eq!(
            fifth.events_added, 0,
            "symlink replacement outside provider root must never be read"
        );
        assert_eq!(ledger.snapshot_at(now()).all.totals.event_count, 10);
    }
}

#[test]
fn persisted_direct_events_survive_legacy_checkpoint_reimport() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    fixture(&home, 2, 1, 2);

    let mut ledger = UsageLedger::open(config(&home, Some(&data)));
    ledger.scan().unwrap();
    ledger.record_event(UsageEvent {
        provider: UsageProvider::Other,
        model: "custom-acp-model".to_owned(),
        session_id: "thr_direct_keep".to_owned(),
        dedup_key: Some("host-run:thr_direct_keep:run_1".to_owned()),
        timestamp: Some(now()),
        tokens: TokenCounts {
            input_tokens: 420,
            output_tokens: 80,
            ..TokenCounts::default()
        },
        reported_cost_usd: Some(0.12),
        accepted: true,
        credential_header_id: None,
    });
    let before = ledger.snapshot_at(now());
    assert!(
        before
            .all
            .by_provider
            .iter()
            .any(|p| p.provider == UsageProvider::Other && p.aggregate.total_tokens == 500)
    );
    drop(ledger);

    // Simulate an older build rewriting the legacy JSON checkpoint file, triggering `reconcile_legacy`.
    let mut legacy_store = CursorStore::default();
    super::scanner::scan_all(&config(&home, None), &mut legacy_store);
    legacy_store.save_atomic(&legacy_path(&data)).unwrap();

    // Reopen: `reconcile_legacy` re-imports file cursors while preserving `active = -1` direct events!
    let reopened = UsageLedger::open(config(&home, Some(&data)));
    let after = reopened.snapshot_at(now());
    let other = after
        .all
        .by_provider
        .iter()
        .find(|p| p.provider == UsageProvider::Other)
        .expect("persisted direct event must survive legacy checkpoint reimport");
    assert_eq!(other.aggregate.total_tokens, 500);
    assert_eq!(other.aggregate.reported_cost_usd, Some(0.12));
}

#[test]
fn rollup_query_matches_full_scan_and_is_fast_on_250k_events() {
    use std::time::Instant;

    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    let ledger = UsageLedger::open(config(&home, Some(&data)));
    assert!(ledger.uses_database());

    // Populate 250,000 realistic events across 100 cursors and 90 days (mix of Codex, Claude, Grok,
    // keyed and unkeyed) directly into SQLite, then build materialized rollups once.
    let end_ts = now();
    let start_secs = end_ts.timestamp() - 90 * 86_400;
    let db_path = db_path_for(&legacy_path(&data));
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        let mut cursor_stmt = conn
            .prepare("INSERT INTO cursors (active, file_key, archived_ord, state) VALUES (1, ?1, NULL, '{}')")
            .unwrap();
        let mut ev_stmt = conn
            .prepare(
                "INSERT INTO events (
                    cursor_id, seq, provider, model, session_id, dedup_key, ts_secs, ts_nanos,
                    input_tokens, cache_read_tokens, cache_write_tokens, cache_write_5m_tokens,
                    cache_write_1h_tokens, output_tokens, reasoning_tokens, reported_cost_usd
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?9, ?10, NULL, NULL, ?11, ?12, NULL)",
            )
            .unwrap();
        let providers = [
            ("codex", "gpt-5.4"),
            ("claude", "claude-sonnet-4-5"),
            ("grok", "grok-4.6-build"),
        ];
        for c in 0..100i64 {
            let key = format!("/synthetic/session-{c:03}.jsonl");
            cursor_stmt.execute([&key]).unwrap();
            let cid = conn.last_insert_rowid();
            let (prov, model) = providers[(c as usize) % providers.len()];
            let session_id = format!("sess-{c:03}");
            // Spread each cursor across a realistic 4-hour cluster inside the 90-day span.
            let cluster_start = start_secs + (c * 90 * 86_400) / 100;
            for seq in 0..2_500i64 {
                let ts = cluster_start + (seq * 5);
                let dk: Option<String> = (prov == "claude").then(|| format!("cl:{c}:{seq}"));
                ev_stmt
                    .execute(rusqlite::params![
                        cid,
                        seq,
                        prov,
                        model,
                        session_id,
                        dk,
                        ts,
                        100i64 + (seq % 50),
                        500i64,
                        20i64,
                        40i64,
                        10i64
                    ])
                    .unwrap();
            }
        }
        drop(cursor_stmt);
        drop(ev_stmt);
        conn.execute_batch("COMMIT").unwrap();
    }
    drop(ledger);

    // Reopen and warm rollups once (simulating post-migration / steady state).
    let reopened = UsageLedger::open(config(&home, Some(&data)));
    let warmup = reopened.snapshot_at(end_ts);
    assert_eq!(warmup.all.totals.event_count, 250_000);

    // Measure materialized rollup query latency (average of 5 runs).
    let t_rollup = Instant::now();
    let mut rollup_snap = warmup.clone();
    for _ in 0..5 {
        rollup_snap = reopened.snapshot_at(end_ts);
    }
    let rollup_avg_ms = t_rollup.elapsed().as_secs_f64() * 1000.0 / 5.0;

    // Measure legacy full-scan `visit_deduped` latency on the exact same 250,000-row SQLite DB.
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let t_legacy = Instant::now();
    let mut acc = super::aggregate::SnapshotAccumulator::new(
        end_ts,
        super::aggregate::start_of_day_in_tz(end_ts, &chrono::Utc),
        &chrono::Utc,
        Some(reopened.pricing_catalog()),
    );
    visit_deduped(
        &conn,
        None,
        &[],
        Grouping::ProviderAndKey,
        false,
        &mut |ev| acc.add(ev),
    )
    .unwrap();
    let legacy_snap = acc.finish();
    let legacy_ms = t_legacy.elapsed().as_secs_f64() * 1000.0;

    eprintln!(
        "250k-event SQLite benchmark: rollup={rollup_avg_ms:.2}ms vs legacy_full_scan={legacy_ms:.2}ms (speedup={:.1}x)",
        legacy_ms / rollup_avg_ms.max(0.01)
    );

    assert_eq!(
        rollup_snap, legacy_snap,
        "250k-event materialized rollup must match legacy full-scan bit-for-bit"
    );
    assert!(
        rollup_avg_ms * 5.0 < legacy_ms,
        "expected materialized rollup ({rollup_avg_ms:.2}ms) to be >5x faster than legacy full scan ({legacy_ms:.2}ms)"
    );
}

fn wal_bytes(db: &Path) -> u64 {
    let mut wal = db.as_os_str().to_owned();
    wal.push("-wal");
    fs::metadata(wal).map_or(0, |meta| meta.len())
}

fn pragma_i64(conn: &rusqlite::Connection, name: &str) -> i64 {
    conn.pragma_query_value(None, name, |row| row.get(0))
        .unwrap()
}

#[test]
fn a_new_ledger_database_is_incremental_with_a_bounded_wal() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    fixture(&home, 20, 4, 6);
    let mut ledger = UsageLedger::open(config(&home, Some(&data)));
    ledger.scan().unwrap();
    drop(ledger);

    let (db, _) = open_direct(&data);
    let conn = db.connection();
    assert_eq!(
        pragma_i64(conn, "auto_vacuum"),
        2,
        "auto_vacuum = INCREMENTAL"
    );
    assert_eq!(pragma_i64(conn, "journal_size_limit"), 64 * 1024 * 1024);
}

#[test]
fn a_legacy_ledger_database_is_vacuumed_to_incremental_by_its_next_scan_without_losing_history() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    fixture(&home, 40, 6, 6);
    let mut ledger = UsageLedger::open(config(&home, Some(&data)));
    ledger.scan().unwrap();
    let before = ledger.snapshot_at(now());
    let raw_before: Vec<UsageEvent> = ledger.raw_events().cloned().collect();
    drop(ledger);

    // Rewrite it the way older builds left it: auto_vacuum NONE and a large freelist.
    let db_path = db_path_for(&legacy_path(&data));
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "PRAGMA auto_vacuum = NONE; VACUUM;
             CREATE TABLE junk (b BLOB);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 600)
             INSERT INTO junk SELECT zeroblob(3500) FROM n;
             DROP TABLE junk;
             PRAGMA wal_checkpoint(TRUNCATE);",
        )
        .unwrap();
        assert_eq!(pragma_i64(&conn, "auto_vacuum"), 0);
        assert!(pragma_i64(&conn, "freelist_count") > 500);
    }
    let legacy_len = fs::metadata(&db_path).unwrap().len();

    // The conversion runs after a scan (always on a blocking worker in the service), never in open.
    let mut ledger = UsageLedger::open(config(&home, Some(&data)));
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        assert_eq!(pragma_i64(&conn, "auto_vacuum"), 0, "open does not VACUUM");
    }
    ledger.scan().unwrap();
    // Checked while the ledger's connection is open: closing the last connection removes the WAL.
    assert_eq!(
        wal_bytes(&db_path),
        0,
        "the conversion leaves no WAL behind"
    );
    assert_eq!(
        ledger.snapshot_at(now()),
        before,
        "history survives the conversion"
    );
    let raw_after: Vec<UsageEvent> = ledger.raw_events().cloned().collect();
    assert_eq!(raw_after, raw_before);
    drop(ledger);

    let conn = rusqlite::Connection::open(&db_path).unwrap();
    assert_eq!(pragma_i64(&conn, "auto_vacuum"), 2);
    assert_eq!(pragma_i64(&conn, "freelist_count"), 0);
    drop(conn);
    assert!(
        fs::metadata(&db_path).unwrap().len() + 500 * 4096 <= legacy_len,
        "the freelist went back to the file system"
    );
}

#[test]
fn a_scan_that_frees_pages_reclaims_them_and_truncates_the_wal() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    fixture(&home, 300, 0, 12);
    let mut ledger = UsageLedger::open(config(&home, Some(&data)));
    ledger.scan().unwrap();
    let db_path = db_path_for(&legacy_path(&data));
    assert_eq!(wal_bytes(&db_path), 0, "an idle scan leaves no WAL behind");

    // Deleting files past the archive cap folds their events into one rollup cursor and deletes
    // the event rows: pages go to the freelist.
    for f in 0..300 {
        fs::remove_file(claude_path(&home, f)).unwrap();
    }
    ledger.scan().unwrap();
    assert_eq!(wal_bytes(&db_path), 0);
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let page_size = pragma_i64(&conn, "page_size");
    let pages = pragma_i64(&conn, "page_count");
    let free = pragma_i64(&conn, "freelist_count");
    // At most the 5% budget stays free once the bounded reclaim caught up.
    assert!(
        free * page_size <= (pages * page_size) * 5 / 100 + 256 * page_size,
        "freelist {free} of {pages} pages"
    );
    drop(conn);
    assert_eq!(ledger.cursor_store().files.len(), 0);
}

/// #6572: interrupting `UsageLedger::scan_with_cancel` mid-scan stops before subsequent files,
/// rolls back uncommitted SQLite writes cleanly, keeps clean-close bookkeeping intact on drop,
/// and lets a subsequent scan on the same ledger instance reload and commit every file cleanly.
#[test]
fn cancelled_scan_rolls_back_cleanly_preserves_clean_close_and_recovers_on_next_scan() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    fixture(&home, 1, 0, 2);

    let cfg = config(&home, Some(&data));
    let mut ledger = UsageLedger::open(cfg.clone());
    ledger.scan().unwrap();
    let baseline = ledger.snapshot_at(now());
    let baseline_events = baseline.all.totals.event_count;
    assert_eq!(baseline_events, 2);

    // Add two more session files and cancel right as the scan enters the second file.
    fixture(&home, 3, 0, 2);
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_in_hook = cancel.clone();
    let files_after_cancel = Arc::new(AtomicUsize::new(0));
    let files_after_hook = files_after_cancel.clone();
    let hook = super::scanner::scan_hook::install(&home, move |path| {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name == "sess-0001.jsonl" {
            cancel_in_hook.store(true, Ordering::SeqCst);
        } else if name == "sess-0002.jsonl" {
            files_after_hook.fetch_add(1, Ordering::SeqCst);
        }
    });

    let err = ledger
        .scan_with_cancel(&cancel)
        .expect_err("mid-scan cancellation must return Interrupted");
    assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);
    assert_eq!(
        files_after_cancel.load(Ordering::SeqCst),
        0,
        "scan must stop before visiting later files"
    );
    drop(hook);

    // Persisted state stayed rolled back to the baseline commit.
    assert_eq!(ledger.snapshot_at(now()), baseline);

    // A subsequent uncancelled scan on the SAME UsageLedger reloads store metadata and commits all files.
    ledger.scan().unwrap();
    let full = ledger.snapshot_at(now());
    let mut mem = UsageLedger::in_memory(cfg.clone());
    mem.scan().unwrap();
    assert_eq!(full, mem.snapshot_at(now()));
    assert_eq!(full.all.totals.event_count, 4);

    // Cancel again on a fourth file, then drop immediately without scanning again: SQLite must still
    // record a clean close so reopening does not need `PRAGMA quick_check`.
    fixture(&home, 4, 0, 2);
    cancel.store(false, Ordering::SeqCst);
    let cancel_second = cancel.clone();
    let hook2 = super::scanner::scan_hook::install(&home, move |path| {
        if path.file_name().and_then(|n| n.to_str()) == Some("sess-0003.jsonl") {
            cancel_second.store(true, Ordering::SeqCst);
        }
    });
    let err2 = ledger
        .scan_with_cancel(&cancel)
        .expect_err("second cancellation must return Interrupted");
    assert_eq!(err2.kind(), std::io::ErrorKind::Interrupted);
    drop(hook2);
    drop(ledger);

    let (db, _) = LedgerDb::open(&legacy_path(&data)).unwrap();
    assert!(
        !db.integrity_checked_on_open(),
        "a cancelled scan rolled back cleanly must still mark clean close on drop"
    );
    drop(db);

    let reopened = UsageLedger::open(cfg);
    assert_eq!(reopened.snapshot_at(now()), full);
}

fn claude_line_at(
    session: &str,
    msg_id: &str,
    req_id: &str,
    ts_iso: &str,
    out_tokens: u64,
) -> String {
    serde_json::json!({
        "type": "assistant",
        "sessionId": session,
        "requestId": req_id,
        "timestamp": ts_iso,
        "message": {
            "id": msg_id,
            "model": "claude-sonnet-4-6",
            "role": "assistant",
            "usage": {
                "input_tokens": 100,
                "cache_read_input_tokens": 200,
                "cache_creation_input_tokens": 10,
                "output_tokens": out_tokens,
            }
        }
    })
    .to_string()
}

#[test]
fn retention_prune_collapses_old_events_preserves_totals_and_survives_append_reset_reappear_and_reprice()
 {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    let ref_now = now();
    let old_ts_1 =
        (ref_now - Duration::days(120)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let old_ts_2 =
        (ref_now - Duration::days(110)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let recent_ts =
        (ref_now - Duration::days(5)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);

    // File 0: mixed >90d + recent events (partial prefix prune -> tests seq stability + append + needs_reset).
    let mixed_path = claude_path(&home, 0);
    let mixed_initial = format!(
        "{}\n{}\n{}\n",
        claude_line_at("s-mixed", "m-old-1", "r-old-1", &old_ts_1, 30),
        claude_line_at("s-mixed", "m-old-2", "r-old-2", &old_ts_2, 40),
        claude_line_at("s-mixed", "m-recent-1", "r-recent-1", &recent_ts, 50),
    );
    write_file(&mixed_path, &mixed_initial);

    // File 1: all >90d events (tests disappear + reappear without double-counting).
    let old_only_path = claude_path(&home, 1);
    let old_only_body = format!(
        "{}\n",
        claude_line_at("s-old-only", "m-only-old", "r-only-old", &old_ts_1, 60),
    );
    write_file(&old_only_path, &old_only_body);

    // File 2: cross-cutoff duplicate of a >90d dedup_key (must NOT be pruned while a recent occurrence exists).
    let cross_old_path = claude_path(&home, 2);
    write_file(
        &cross_old_path,
        &format!(
            "{}\n",
            claude_line_at("s-cross", "m-cross", "r-cross", &old_ts_1, 20),
        ),
    );
    let cross_new_path = claude_path(&home, 3);
    write_file(
        &cross_new_path,
        &format!(
            "{}\n",
            claude_line_at("s-cross", "m-cross", "r-cross", &recent_ts, 80),
        ),
    );

    // Reference in-memory ledger (never prunes).
    let mut mem = UsageLedger::in_memory(UsageLedgerConfig::new(&home, None));
    mem.scan().unwrap();
    let expected_before = mem.snapshot_at(ref_now);

    // Database ledger WITH 90-day retention enabled.
    let mut cfg = UsageLedgerConfig::new(&home, Some(data.clone()));
    cfg.raw_event_retention_days = Some(90);
    let mut db = UsageLedger::open(cfg.clone());
    db.set_prune_controls(Some(ref_now), 0, 50_000);
    db.scan().unwrap();

    // Verify old events & resolved keys were pruned into rollup_frozen_buckets while totals stay exact.
    let db_path = db_path_for(&legacy_path(&data));
    let counts = || -> (i64, i64, i64) {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        let ev: i64 = conn
            .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))
            .unwrap();
        let rk: i64 = conn
            .query_row("SELECT COUNT(*) FROM rollup_resolved_keys", [], |r| {
                r.get(0)
            })
            .unwrap();
        let fb: i64 = conn
            .query_row("SELECT COUNT(*) FROM rollup_frozen_buckets", [], |r| {
                r.get(0)
            })
            .unwrap();
        (ev, rk, fb)
    };
    let (ev_after, rk_after, fb_after) = counts();
    // 3 pruned events (2 from mixed, 1 from old_only); 3 remaining raw events (1 recent in mixed + 2 cross-cutoff).
    assert_eq!(
        ev_after, 3,
        "only recent + cross-cutoff raw events should remain"
    );
    assert_eq!(
        rk_after, 2,
        "only recent + cross-cutoff resolved keys should remain"
    );
    assert!(
        fb_after >= 2,
        "pruned >90d events should populate rollup_frozen_buckets"
    );
    assert_eq!(
        db.snapshot_at(ref_now),
        expected_before,
        "pruned snapshot must match unpruned in-memory ledger bit-for-bit"
    );

    // Idempotency: a second scan prunes nothing and changes no totals.
    db.scan().unwrap();
    assert_eq!(counts(), (ev_after, rk_after, fb_after));
    assert_eq!(db.snapshot_at(ref_now), expected_before);

    // P0-1 regression check: appending to the partially pruned file must NOT hit seq PK collision!
    let appended_line = format!(
        "{}\n",
        claude_line_at("s-mixed", "m-recent-2", "r-recent-2", &recent_ts, 70)
    );
    append(&mixed_path, &appended_line);
    mem.scan().unwrap();
    db.scan().unwrap();
    assert_eq!(db.snapshot_at(ref_now), mem.snapshot_at(ref_now));

    // P0-2 regression check (needs_reset): rewriting the partially pruned file in place (shorter/reset)
    // must NOT double-count its already-pruned >90d prefix!
    let rewritten = format!(
        "{}\n{}\n",
        claude_line_at("s-mixed", "m-old-1", "r-old-1", &old_ts_1, 30),
        claude_line_at("s-mixed", "m-recent-1", "r-recent-1", &recent_ts, 50),
    );
    // Replace with a brand-new file so inode/head changes trigger needs_reset.
    let tmp_replace = mixed_path.with_extension("jsonl.new");
    fs::write(&tmp_replace, &rewritten).unwrap();
    fs::rename(&tmp_replace, &mixed_path).unwrap();
    db.scan().unwrap();
    let after_reset = db.snapshot_at(ref_now);
    // Old events were NOT re-inserted; only m-recent-1 replaced m-recent-1 + m-recent-2 (minus 1 event).
    assert_eq!(
        after_reset.all.totals.event_count,
        mem.snapshot_at(ref_now).all.totals.event_count - 1,
        "needs_reset must not double-count pruned >90d events"
    );

    // P0-2 regression check (disappear/reappear): move away the all-pruned file, scan, then move back.
    let parked = tmp.path().join("parked-old.jsonl");
    fs::rename(&old_only_path, &parked).unwrap();
    db.scan().unwrap();
    let before_reappear = db.snapshot_at(ref_now);
    fs::rename(&parked, &old_only_path).unwrap();
    db.scan().unwrap();
    assert_eq!(
        db.snapshot_at(ref_now),
        before_reappear,
        "reappearing pruned file must match archived identity and not double-count"
    );

    // Pricing catalog change triggers rebuild_rollups: frozen >90d history must survive intact!
    let before_reprice_tokens = db.snapshot_at(ref_now).all.totals.total_tokens;
    let mut overrides = std::collections::BTreeMap::new();
    overrides.insert(
        "claude-sonnet-4-6".to_owned(),
        super::ModelPriceOverride {
            input_per_million: 10.0,
            output_per_million: 20.0,
            cache_read_per_million: None,
            cache_write_per_million: None,
            cache_write_1h_per_million: None,
            reasoning_per_million: None,
        },
    );
    db.set_pricing_overrides(overrides).unwrap();
    let after_reprice = db.snapshot_at(ref_now);
    assert_eq!(
        after_reprice.all.totals.total_tokens, before_reprice_tokens,
        "rebuild_rollups on pricing change must preserve frozen >90d tokens"
    );
}

#[test]
fn idle_unchanged_scan_writes_zero_sqlite_rows_and_append_fast_path_matches_memory() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    let claude_dir = home.join(".claude/projects/perf");
    fs::create_dir_all(&claude_dir).unwrap();
    let log_path = claude_dir.join("session.jsonl");
    let ts1 = "2026-12-28T10:00:00Z";
    let ts2 = "2026-12-28T10:05:00Z";
    let ts3 = "2026-12-28T10:10:00Z";

    let mut content = format!(
        "{}\n{}\n",
        claude_line_at("sess-1", "msg-1", "req-1", ts1, 100),
        claude_line_at("sess-1", "msg-2", "req-2", ts2, 200),
    );
    fs::write(&log_path, &content).unwrap();

    let cfg = config(&home, Some(&data));
    let (mut raw_db, mut store) = LedgerDb::open(&legacy_path(&data)).unwrap();
    let pricing = super::PricingCatalog::load(&cfg);
    raw_db
        .scan_with_mode(
            &mut store,
            &cfg,
            Some(&pricing),
            true,
            &super::scanner::NEVER_CANCELLED,
        )
        .unwrap();

    // Second scan with zero filesystem changes must NOT write any SQLite rows or bump generation.
    assert_eq!(pragma_i64(raw_db.connection(), "wal_autocheckpoint"), 1000);
    let gen_before: String = raw_db
        .connection()
        .query_row("SELECT value FROM meta WHERE key = 'generation'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let changes_before = raw_db.connection().total_changes();
    raw_db
        .scan_with_mode(
            &mut store,
            &cfg,
            Some(&pricing),
            true,
            &super::scanner::NEVER_CANCELLED,
        )
        .unwrap();
    let gen_after: String = raw_db
        .connection()
        .query_row("SELECT value FROM meta WHERE key = 'generation'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(
        gen_before, gen_after,
        "unchanged idle scan must not bump meta.generation"
    );
    assert_eq!(
        raw_db.connection().total_changes(),
        changes_before,
        "unchanged idle scan must execute zero SQLite mutations"
    );
    drop(raw_db);

    // Pure append fast path + prefix-dirty duplicate merge parity with in-memory ledger.
    let mut db = UsageLedger::open(cfg.clone());
    content.push_str(&claude_line_at("sess-1", "msg-3", "req-3", ts3, 300));
    content.push('\n');
    fs::write(&log_path, &content).unwrap();
    db.scan().unwrap();

    content.push_str(&claude_line_at("sess-1", "msg-1", "req-1", ts1, 450));
    content.push('\n');
    fs::write(&log_path, &content).unwrap();
    db.scan().unwrap();

    let mut mem = UsageLedger::in_memory(cfg.clone());
    mem.scan().unwrap();
    let ref_now = chrono::DateTime::parse_from_rfc3339("2026-12-28T12:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let db_totals = db.snapshot_at(ref_now).all.totals;
    let mem_totals = mem.snapshot_at(ref_now).all.totals;
    assert_eq!(
        db_totals.output_tokens, 950,
        "expected msg-1(450) + msg-2(200) + msg-3(300) output tokens"
    );
    assert_eq!(
        db_totals, mem_totals,
        "append fast path + prefix-dirty duplicate merge must match in-memory totals exactly"
    );

    // Reopen verifies EXISTS-based load_store restores cursor.has_events() cleanly.
    drop(db);
    let reopened = UsageLedger::open(cfg);
    assert!(
        !reopened.cursor_store().files.is_empty(),
        "reopened store must retain the tracked file cursor"
    );
    assert!(
        reopened
            .cursor_store()
            .files
            .values()
            .all(|c| c.has_events()),
        "reopened cursors with stored events must report has_events() == true"
    );
}
