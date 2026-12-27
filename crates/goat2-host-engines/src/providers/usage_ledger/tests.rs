//! End-to-end fixture and edge-case tests for the host-internal Usage Ledger.
//!
//! All tests run exclusively against synthetic fixture files copied into a temporary
//! `HOME` (`tempfile::TempDir`). These tests never read or write the host's real
//! `~/.codex` or `~/.claude` directories.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use tempfile::TempDir;

use super::*;

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("usage_ledger")
}

fn copy_fixture(fixture_name: &str, dest: &Path) {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).expect("create fixture parent dir");
    }
    fs::copy(fixtures_dir().join(fixture_name), dest).expect("copy synthetic fixture");
}

fn parse_utc(raw: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(raw)
        .expect("valid RFC3339 timestamp")
        .with_timezone(&Utc)
}

fn assert_approx(actual: f64, expected: f64) {
    let diff = (actual - expected).abs();
    assert!(
        diff < 1e-9,
        "expected {expected}, got {actual} (diff {diff})"
    );
}

#[test]
fn scans_synthetic_codex_and_claude_fixtures_accurately() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");

    let codex_file = home
        .join(".codex")
        .join("sessions")
        .join("2026")
        .join("11")
        .join("30")
        .join("rollout-2026-11-30T10-00-00-codex-sess-001.jsonl");
    let claude_file = home
        .join(".claude")
        .join("projects")
        .join("example-project")
        .join("claude-sess-001.jsonl");

    copy_fixture("codex_session_basic.jsonl", &codex_file);
    copy_fixture("claude_project_basic.jsonl", &claude_file);

    let mut ledger = UsageLedger::open(UsageLedgerConfig::new(&home, Some(data.clone())));
    let stats = ledger.scan().expect("initial scan");

    assert_eq!(stats.files_discovered, 2);
    assert_eq!(stats.files_scanned, 2);
    assert_eq!(stats.files_skipped_unchanged, 0);
    assert_eq!(stats.files_reset_rotated, 0);
    assert_eq!(stats.malformed_lines_skipped, 0);
    assert_eq!(stats.oversized_lines_skipped, 0);
    assert_eq!(stats.partial_trailing_files, 0);
    // Codex: 2 delta events (null info + duplicate skipped).
    // Claude: 2 logical messages (streaming chunks for msg_stream_01 merged in-place + msg_second_02).
    assert_eq!(stats.events_added, 4);

    let now = parse_utc("2026-11-30T12:00:00Z");
    let snap = ledger.snapshot_at(now);

    // Codex totals:
    //   Turn 1 (gpt-5.4): input=600, cache_read=400, output=150, reasoning=100 (total=1250)
    //   Turn 2 (gpt-5.4-mini): input=500, cache_read=1000, output=150, reasoning=50 (total=1700)
    //   Codex sum: input=1100, cache_read=1400, cache_write=0, output=300, reasoning=150 (total=2950)
    let codex_row = snap
        .today
        .by_provider
        .iter()
        .find(|r| r.provider == UsageProvider::Codex)
        .expect("codex provider row");
    assert_eq!(codex_row.aggregate.event_count, 2);
    assert_eq!(codex_row.aggregate.input_tokens, 1100);
    assert_eq!(codex_row.aggregate.cache_read_tokens, 1400);
    assert_eq!(codex_row.aggregate.cache_write_tokens, 0);
    assert_eq!(codex_row.aggregate.output_tokens, 300);
    assert_eq!(codex_row.aggregate.reasoning_tokens, 150);
    assert_eq!(codex_row.aggregate.total_tokens, 2950);
    assert_approx(codex_row.aggregate.cache_hit_rate, 1400.0 / 2500.0);
    // Codex cost:
    //   gpt-5.4: (600*2.50 + 400*0.25 + 150*15.00 + 100*15.00) / 1e6 = 5350 / 1e6 = 0.00535
    //   gpt-5.4-mini: (500*0.75 + 1000*0.075 + 150*4.50 + 50*4.50) / 1e6 = 1350 / 1e6 = 0.00135
    //   Total: 0.00670
    assert_approx(codex_row.aggregate.estimated_cost_usd, 0.0067);
    assert_eq!(codex_row.aggregate.reported_cost_usd, None);
    assert_approx(codex_row.aggregate.effective_cost_usd, 0.0067);

    // Claude totals:
    //   msg_stream_01 (claude-sonnet-4-6): input=500, cache_read=2000, cache_write=1000 (5m=600, 1h=400), output=180
    //   msg_second_02 (claude-opus-4-6): input=200, cache_read=5000, cache_write=0, output=400, reported=0.0425
    //   Claude sum: input=700, cache_read=7000, cache_write=1000, output=580, reasoning=0 (total=9280)
    let claude_row = snap
        .today
        .by_provider
        .iter()
        .find(|r| r.provider == UsageProvider::Claude)
        .expect("claude provider row");
    assert_eq!(claude_row.aggregate.event_count, 2);
    assert_eq!(claude_row.aggregate.input_tokens, 700);
    assert_eq!(claude_row.aggregate.cache_read_tokens, 7000);
    assert_eq!(claude_row.aggregate.cache_write_tokens, 1000);
    assert_eq!(claude_row.aggregate.output_tokens, 580);
    assert_eq!(claude_row.aggregate.reasoning_tokens, 0);
    assert_eq!(claude_row.aggregate.total_tokens, 9280);
    assert_approx(claude_row.aggregate.cache_hit_rate, 7000.0 / 8700.0);
    // Claude estimated cost:
    //   msg_stream_01 (claude-sonnet-4-6: in=3, cr=0.3, cw5=3.75, cw1h=6, out=15):
    //     (500*3 + 2000*0.3 + 600*3.75 + 400*6 + 180*15) / 1e6 = (1500 + 600 + 2250 + 2400 + 2700) / 1e6 = 0.00945
    //   msg_second_02 (claude-opus-4-6: in=5, cr=0.5, out=25):
    //     (200*5 + 5000*0.5 + 400*25) / 1e6 = (1000 + 2500 + 10000) / 1e6 = 0.01350
    //   Estimated total = 0.02295
    //   Reported total = Some(0.0425)
    //   Effective total = 0.00945 + 0.0425 = 0.05195
    assert_approx(claude_row.aggregate.estimated_cost_usd, 0.02295);
    assert_approx(
        claude_row.aggregate.reported_cost_usd.expect("reported"),
        0.0425,
    );
    assert_approx(claude_row.aggregate.effective_cost_usd, 0.05195);

    // Session grouping captures both models on codex-sess-001 and claude-sess-001.
    let codex_sess = snap
        .today
        .by_session
        .iter()
        .find(|s| s.session_id == "codex-sess-001")
        .expect("codex session row");
    assert_eq!(
        codex_sess.models,
        vec!["gpt-5.4".to_owned(), "gpt-5.4-mini".to_owned()]
    );

    let claude_sess = snap
        .today
        .by_session
        .iter()
        .find(|s| s.session_id == "claude-sess-001")
        .expect("claude session row");
    assert_eq!(
        claude_sess.models,
        vec!["claude-opus-4-6".to_owned(), "claude-sonnet-4-6".to_owned()]
    );

    // The ledger database exists and on Unix has 0o600 permissions.
    let db_path = data.join("usage-ledger-cursor.sqlite3");
    assert!(db_path.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&db_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn incremental_resume_advances_offset_across_restarts_without_double_counting() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");

    let codex_file = home
        .join(".codex")
        .join("sessions")
        .join("2026")
        .join("11")
        .join("30")
        .join("session.jsonl");
    let claude_file = home
        .join(".claude")
        .join("projects")
        .join("demo")
        .join("session.jsonl");

    copy_fixture("codex_session_basic.jsonl", &codex_file);
    copy_fixture("claude_project_basic.jsonl", &claude_file);

    let config = UsageLedgerConfig::new(&home, Some(data));
    let mut ledger = UsageLedger::open(config.clone());
    let first = ledger.scan().expect("scan 1");
    assert_eq!(first.events_added, 4);

    let initial_codex_offset = fs::metadata(&codex_file).unwrap().len();
    let initial_claude_offset = fs::metadata(&claude_file).unwrap().len();

    // Second scan with no file changes must skip both files with zero bytes read.
    let second = ledger.scan().expect("scan 2");
    assert_eq!(second.files_skipped_unchanged, 2);
    assert_eq!(second.files_scanned, 0);
    assert_eq!(second.bytes_read, 0);
    assert_eq!(second.events_added, 0);

    // Append one new Codex token_count line (relying on persisted session_id, last_model
    // "gpt-5.4-mini", and previous cumulative totals) and one new Claude assistant line.
    let appended_codex = concat!(
        r#"{"timestamp":"2026-11-30T10:05:00.000Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":3000,"cached_input_tokens":1800,"output_tokens":550,"reasoning_output_tokens":175,"total_tokens":3550},"last_token_usage":{"input_tokens":500,"cached_input_tokens":400,"output_tokens":100,"reasoning_output_tokens":25,"total_tokens":600}}}}"#,
        "\n"
    );
    let appended_claude = concat!(
        r#"{"type":"assistant","sessionId":"claude-sess-001","uuid":"a-004","timestamp":"2026-11-30T10:06:00.000Z","message":{"id":"msg_third_03","type":"message","role":"assistant","model":"claude-haiku-4-5","usage":{"input_tokens":400,"cache_read_input_tokens":100,"cache_creation_input_tokens":0,"output_tokens":100}}}"#,
        "\n"
    );

    OpenOptions::new()
        .append(true)
        .open(&codex_file)
        .unwrap()
        .write_all(appended_codex.as_bytes())
        .unwrap();
    OpenOptions::new()
        .append(true)
        .open(&claude_file)
        .unwrap()
        .write_all(appended_claude.as_bytes())
        .unwrap();

    // Reopen a brand-new UsageLedger instance from the persisted cursor (simulating host restart).
    let mut reopened = UsageLedger::open(config);
    let third = reopened.scan().expect("scan 3 after restart");
    assert_eq!(third.files_scanned, 2);
    assert_eq!(third.files_reset_rotated, 0);
    assert_eq!(third.events_added, 2);
    assert_eq!(
        third.bytes_read,
        (appended_codex.len() + appended_claude.len()) as u64
    );

    // Verify offsets advanced strictly past initial sizes.
    let new_codex_len = fs::metadata(&codex_file).unwrap().len();
    let new_claude_len = fs::metadata(&claude_file).unwrap().len();
    assert!(new_codex_len > initial_codex_offset);
    assert!(new_claude_len > initial_claude_offset);

    let now = parse_utc("2026-11-30T12:00:00Z");
    let snap = reopened.snapshot_at(now);

    // Codex total tokens = 2950 + 600 = 3550; persisted session_id & last_model ("gpt-5.4-mini") preserved!
    let codex = snap
        .today
        .by_provider
        .iter()
        .find(|r| r.provider == UsageProvider::Codex)
        .unwrap();
    assert_eq!(codex.aggregate.total_tokens, 3550);
    assert_eq!(codex.aggregate.input_tokens, 1200);
    assert_eq!(codex.aggregate.cache_read_tokens, 1800);
    assert_eq!(codex.aggregate.output_tokens, 375);
    assert_eq!(codex.aggregate.reasoning_tokens, 175);

    let mini_row = snap
        .today
        .by_model
        .iter()
        .find(|r| r.model == "gpt-5.4-mini")
        .expect("appended codex event inherited gpt-5.4-mini");
    assert_eq!(mini_row.aggregate.event_count, 2);
    assert_eq!(mini_row.aggregate.total_tokens, 1700 + 600);

    // Claude total tokens = 9280 + 600 = 9880.
    let claude = snap
        .today
        .by_provider
        .iter()
        .find(|r| r.provider == UsageProvider::Claude)
        .unwrap();
    assert_eq!(claude.aggregate.total_tokens, 9880);
}

#[test]
fn partial_trailing_line_waits_for_newline_before_committing_offset() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let claude_file = home
        .join(".claude")
        .join("projects")
        .join("partial")
        .join("sess.jsonl");
    fs::create_dir_all(claude_file.parent().unwrap()).unwrap();

    let line1 = concat!(
        r#"{"type":"assistant","sessionId":"s-partial","timestamp":"2026-11-30T10:00:00Z","message":{"id":"m1","model":"claude-haiku-4-5","usage":{"input_tokens":100,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"output_tokens":50}}}"#,
        "\n"
    );
    let line2_part_a = r#"{"type":"assistant","sessionId":"s-partial","timestamp":"2026-11-30T10:01:00Z","message":{"id":"m2","model":"claude-haiku-4-5","usage":{"input_tokens":200,"#;
    let line2_part_b = concat!(
        r#""cache_read_input_tokens":50,"cache_creation_input_tokens":0,"output_tokens":75}}}"#,
        "\n"
    );

    fs::write(&claude_file, format!("{line1}{line2_part_a}")).unwrap();

    let mut ledger = UsageLedger::in_memory(UsageLedgerConfig::new(&home, None));
    let s1 = ledger.scan().unwrap();
    assert_eq!(s1.events_added, 1);
    assert_eq!(s1.malformed_lines_skipped, 0);
    assert_eq!(s1.partial_trailing_files, 1);
    assert_eq!(s1.bytes_read, line1.len() as u64);

    // Re-scanning while still partial must NOT double-count line 1 or fail line 2.
    let s2 = ledger.scan().unwrap();
    assert_eq!(s2.events_added, 0);
    assert_eq!(s2.malformed_lines_skipped, 0);
    assert_eq!(s2.partial_trailing_files, 1);

    // Finish writing line 2 with trailing newline.
    OpenOptions::new()
        .append(true)
        .open(&claude_file)
        .unwrap()
        .write_all(line2_part_b.as_bytes())
        .unwrap();

    let s3 = ledger.scan().unwrap();
    assert_eq!(s3.events_added, 1);
    assert_eq!(s3.malformed_lines_skipped, 0);
    assert_eq!(s3.partial_trailing_files, 0);

    let snap = ledger.snapshot_at(parse_utc("2026-11-30T12:00:00Z"));
    assert_eq!(snap.today.totals.event_count, 2);
    assert_eq!(snap.today.totals.input_tokens, 300);
    assert_eq!(snap.today.totals.cache_read_tokens, 50);
    assert_eq!(snap.today.totals.output_tokens, 125);
    assert_eq!(snap.today.totals.total_tokens, 475);
}

#[test]
fn truncation_in_place_rotation_and_deletion_reset_or_prune_cleanly() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let codex_file = home
        .join(".codex")
        .join("sessions")
        .join("2026")
        .join("11")
        .join("30")
        .join("rot.jsonl");
    copy_fixture("codex_session_basic.jsonl", &codex_file);

    let mut ledger = UsageLedger::in_memory(UsageLedgerConfig::new(&home, None));
    let s1 = ledger.scan().unwrap();
    assert_eq!(s1.events_added, 2);
    let now = parse_utc("2026-11-30T12:00:00Z");
    assert_eq!(ledger.snapshot_at(now).today.totals.total_tokens, 2950);

    // Case A: Truncate to a shorter file with completely new events.
    let truncated_content = concat!(
        r#"{"timestamp":"2026-11-30T11:00:00Z","type":"session_meta","payload":{"id":"rot-trunc","model":"gpt-5.4"}}"#,
        "\n",
        r#"{"timestamp":"2026-11-30T11:00:05Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":500,"cached_input_tokens":100,"output_tokens":100,"reasoning_output_tokens":0,"total_tokens":600}}}}"#,
        "\n"
    );
    fs::write(&codex_file, truncated_content).unwrap();

    let s2 = ledger.scan().unwrap();
    assert_eq!(s2.files_reset_rotated, 1);
    assert_eq!(s2.events_added, 1);
    let snap2 = ledger.snapshot_at(now);
    assert_eq!(snap2.today.totals.event_count, 1);
    assert_eq!(snap2.today.totals.total_tokens, 600);
    assert_eq!(snap2.today.by_session[0].session_id, "rot-trunc");

    // Case B: In-place overwrite with LARGER content (same inode, file_len > old offset,
    // different head hash!). Must detect rotation via head_hash and reset.
    let larger_rotated = format!(
        "{}\n{}\n{}\n",
        r#"{"timestamp":"2026-11-30T11:10:00Z","type":"session_meta","payload":{"id":"rot-larger","model":"gpt-5.4-mini","padding":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}"#,
        r#"{"timestamp":"2026-11-30T11:10:05Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":800,"cached_input_tokens":200,"output_tokens":100,"reasoning_output_tokens":0,"total_tokens":900}}}}"#,
        r#"{"timestamp":"2026-11-30T11:10:10Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":300,"output_tokens":200,"reasoning_output_tokens":0,"total_tokens":1200}}}}"#
    );
    assert!(larger_rotated.len() > truncated_content.len());
    {
        let mut f = OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&codex_file)
            .unwrap();
        f.write_all(larger_rotated.as_bytes()).unwrap();
    }

    let s3 = ledger.scan().unwrap();
    assert_eq!(s3.files_reset_rotated, 1);
    assert_eq!(s3.events_added, 2);
    let snap3 = ledger.snapshot_at(now);
    assert_eq!(snap3.today.totals.event_count, 2);
    assert_eq!(snap3.today.totals.total_tokens, 1200);
    assert_eq!(snap3.today.by_session[0].session_id, "rot-larger");

    // Case C: Delete file -> pruned from active cursors while preserving historical totals.
    fs::remove_file(&codex_file).unwrap();
    let s4 = ledger.scan().unwrap();
    assert_eq!(s4.files_pruned, 1);
    assert!(ledger.cursor_store().files.is_empty());
    assert_eq!(ledger.snapshot_at(now).all.totals.event_count, 2);
    assert_eq!(ledger.snapshot_at(now).all.totals.total_tokens, 1200);
}

#[test]
fn malformed_lines_unknown_models_and_oversized_lines_are_handled_safely() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let edge_file = home
        .join(".claude")
        .join("projects")
        .join("edge")
        .join("malformed_and_edge.jsonl");
    copy_fixture("malformed_and_edge.jsonl", &edge_file);

    let mut ledger = UsageLedger::in_memory(UsageLedgerConfig::new(&home, None));
    let stats = ledger.scan().unwrap();
    assert_eq!(stats.malformed_lines_skipped, 1);
    assert_eq!(stats.events_added, 3);

    let now = parse_utc("2026-11-30T12:00:00Z");
    let snap = ledger.snapshot_at(now);
    // 3 valid events:
    //   1) custom-local-llm-99b (unpriced, no reported cost): 100 in + 50 out = 150
    //   2) vendor/mystery-model (unpriced, reported cost = 0.0075): 300 in + 100 cr + 100 out = 500
    //   3) claude-haiku-4-5 (priced: in=1, cr=0.1, out=5): 250 in + 50 cr + 75 out = 375
    //      est = (250*1 + 50*0.1 + 75*5) / 1e6 = 630 / 1e6 = 0.00063
    assert_eq!(snap.today.totals.event_count, 3);
    assert_eq!(snap.today.totals.total_tokens, 150 + 500 + 375);
    assert_eq!(snap.today.totals.priced_event_count, 2);
    assert_eq!(snap.today.totals.unpriced_event_count, 1);
    assert_approx(snap.today.totals.estimated_cost_usd, 0.00063);
    assert_approx(
        snap.today.totals.reported_cost_usd.expect("reported"),
        0.0075,
    );
    assert_approx(snap.today.totals.effective_cost_usd, 0.0075 + 0.00063);

    // Oversized line & small per-scan budget test in a separate temp home.
    let tmp2 = TempDir::new().expect("tempdir");
    let home2 = tmp2.path().join("home");
    let big_file = home2
        .join(".claude")
        .join("projects")
        .join("big")
        .join("oversized.jsonl");
    fs::create_dir_all(big_file.parent().unwrap()).unwrap();

    let valid1 = r#"{"type":"assistant","sessionId":"s-big","timestamp":"2026-11-30T11:00:00Z","message":{"id":"b1","model":"claude-haiku-4-5","usage":{"input_tokens":10,"output_tokens":5}}}"#;
    let huge_payload = "x".repeat(1024);
    let huge_line = format!(
        r#"{{"type":"user","sessionId":"s-big","message":{{"role":"user","content":"{huge_payload}"}}}}"#
    );
    let valid2 = r#"{"type":"assistant","sessionId":"s-big","timestamp":"2026-11-30T11:01:00Z","message":{"id":"b2","model":"claude-haiku-4-5","usage":{"input_tokens":20,"output_tokens":10}}}"#;
    fs::write(&big_file, format!("{valid1}\n{huge_line}\n{valid2}\n")).unwrap();

    let mut cfg = UsageLedgerConfig::new(&home2, None);
    cfg.max_line_bytes = 300;
    cfg.max_bytes_per_file_per_scan = 400;

    let mut bounded = UsageLedger::in_memory(cfg);
    let mut total_events = 0usize;
    let mut total_oversized = 0usize;
    for _ in 0..5 {
        let pass = bounded.scan().unwrap();
        total_events += pass.events_added;
        total_oversized += pass.oversized_lines_skipped;
    }
    assert_eq!(total_oversized, 1);
    assert_eq!(total_events, 2);
    assert_eq!(bounded.snapshot_at(now).today.totals.total_tokens, 45);
}

#[test]
fn corrupted_or_incompatible_cursor_file_recovers_cleanly() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    let claude_file = home
        .join(".claude")
        .join("projects")
        .join("recover")
        .join("sess.jsonl");
    copy_fixture("claude_project_basic.jsonl", &claude_file);

    // A corrupt or incompatible legacy cursor file never blocks the ledger: it is set aside (kept
    // under an `.invalid-<secs>` name) and the history is rebuilt from the logs.
    let cases: [&[u8]; 2] = [b"{not valid cursor json", br#"{"version":999,"files":{}}"#];
    for (i, bytes) in cases.into_iter().enumerate() {
        let data = data.join(i.to_string());
        fs::create_dir_all(&data).unwrap();
        let cursor_path = data.join("usage-ledger-cursor.json");
        fs::write(&cursor_path, bytes).unwrap();
        let mut ledger = UsageLedger::open(UsageLedgerConfig::new(&home, Some(data.clone())));
        assert!(ledger.uses_database());
        let stats = ledger.scan().unwrap();
        assert_eq!(stats.events_added, 2);
        let kept: Vec<_> = fs::read_dir(&data)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".invalid-"))
            .collect();
        assert_eq!(kept.len(), 1, "the unreadable cursor file is kept aside");
        assert_eq!(fs::read(kept[0].path()).unwrap(), bytes);
    }
}

#[test]
fn multi_window_aggregation_across_all_four_providers() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let mut ledger = UsageLedger::in_memory(UsageLedgerConfig::new(&home, None));

    let now = parse_utc("2026-11-30T16:00:00Z");

    // Today: Codex gpt-5.4
    ledger.record_event(UsageEvent {
        provider: UsageProvider::Codex,
        model: "gpt-5.4".into(),
        session_id: "sess-codex-today".into(),
        dedup_key: None,
        timestamp: Some(parse_utc("2026-11-30T08:00:00Z")),
        tokens: TokenCounts {
            input_tokens: 1_000,
            cache_read_tokens: 1_000,
            output_tokens: 200,
            reasoning_tokens: 100,
            ..Default::default()
        },
        reported_cost_usd: None,
        accepted: true,
        credential_header_id: None,
    });

    // 3 days ago (in 7d, 30d, all; NOT today): Claude claude-sonnet-5-5
    ledger.record_event(UsageEvent {
        provider: UsageProvider::Claude,
        model: "claude-sonnet-5-5".into(),
        session_id: "sess-claude-3d".into(),
        dedup_key: None,
        timestamp: Some(parse_utc("2026-11-27T12:00:00Z")),
        tokens: TokenCounts {
            input_tokens: 2_000,
            cache_read_tokens: 4_000,
            cache_write_tokens: 500,
            output_tokens: 500,
            ..Default::default()
        },
        reported_cost_usd: None,
        accepted: true,
        credential_header_id: None,
    });

    // 15 days ago (in 30d, all; NOT today/7d): Gemini gemini-4-neon
    ledger.record_event(UsageEvent {
        provider: UsageProvider::Gemini,
        model: "gemini-4-neon".into(),
        session_id: "sess-gemini-15d".into(),
        dedup_key: None,
        timestamp: Some(parse_utc("2026-11-15T12:00:00Z")),
        tokens: TokenCounts {
            input_tokens: 3_000,
            cache_read_tokens: 1_000,
            output_tokens: 1_000,
            reasoning_tokens: 500,
            ..Default::default()
        },
        reported_cost_usd: None,
        accepted: true,
        credential_header_id: None,
    });

    // 60 days ago (in all ONLY): Grok grok-4.7
    ledger.record_event(UsageEvent {
        provider: UsageProvider::Grok,
        model: "xai/grok-4.7".into(),
        session_id: "sess-grok-60d".into(),
        dedup_key: None,
        timestamp: Some(parse_utc("2026-10-01T12:00:00Z")),
        tokens: TokenCounts {
            input_tokens: 4_000,
            output_tokens: 1_000,
            ..Default::default()
        },
        reported_cost_usd: None,
        accepted: true,
        credential_header_id: None,
    });

    let snap = ledger.snapshot_at(now);
    assert_eq!(snap.today.totals.event_count, 1);
    assert_eq!(snap.today.by_provider.len(), 1);
    assert_eq!(snap.today.by_provider[0].provider, UsageProvider::Codex);

    assert_eq!(snap.week_7d.totals.event_count, 2);
    assert_eq!(snap.week_7d.by_provider.len(), 2);

    assert_eq!(snap.month_30d.totals.event_count, 3);
    assert_eq!(snap.month_30d.by_provider.len(), 3);

    assert_eq!(snap.all.totals.event_count, 4);
    assert_eq!(snap.all.by_provider.len(), 4);
    assert_eq!(snap.all.totals.priced_event_count, 4);
    assert_eq!(snap.all.totals.unpriced_event_count, 0);
    assert!(snap.all.totals.effective_cost_usd > 0.0);

    // bucket_at matches snapshot_at for every window.
    assert_eq!(ledger.bucket_at(UsageWindow::Today, now), snap.today);
    assert_eq!(ledger.bucket_at(UsageWindow::Week7d, now), snap.week_7d);
    assert_eq!(ledger.bucket_at(UsageWindow::Month30d, now), snap.month_30d);
    assert_eq!(ledger.bucket_at(UsageWindow::All, now), snap.all);
}

#[test]
fn resumed_claude_transcript_deduplicates_across_files_and_survives_original_deletion() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    let project_dir = home.join(".claude").join("projects").join("resume-proj");
    fs::create_dir_all(&project_dir).unwrap();

    let orig_file = project_dir.join("001-original.jsonl");
    let resumed_file = project_dir.join("002-resumed.jsonl");

    // Original transcript with two assistant messages carrying message.id + requestId.
    let orig_content = concat!(
        r#"{"type":"assistant","sessionId":"sess-orig","requestId":"req_101","timestamp":"2026-11-30T09:00:00Z","message":{"id":"msg_101","model":"claude-sonnet-4-6","usage":{"input_tokens":500,"cache_read_input_tokens":1000,"cache_creation_input_tokens":200,"output_tokens":100}}}"#,
        "\n",
        r#"{"type":"assistant","sessionId":"sess-orig","requestId":"req_102","timestamp":"2026-11-30T09:02:00Z","message":{"id":"msg_102","model":"claude-sonnet-4-6","usage":{"input_tokens":300,"cache_read_input_tokens":2000,"cache_creation_input_tokens":0,"output_tokens":50}}}"#,
        "\n"
    );
    // Resumed/forked transcript copies both messages (keeping message.id + requestId, with
    // msg_102 having higher final output_tokens=150) and adds a third new message.
    let resumed_content = concat!(
        r#"{"type":"assistant","sessionId":"sess-resumed","requestId":"req_101","timestamp":"2026-11-30T09:00:00Z","message":{"id":"msg_101","model":"claude-sonnet-4-6","usage":{"input_tokens":500,"cache_read_input_tokens":1000,"cache_creation_input_tokens":200,"output_tokens":100}}}"#,
        "\n",
        r#"{"type":"assistant","sessionId":"sess-resumed","requestId":"req_102","timestamp":"2026-11-30T09:02:05Z","message":{"id":"msg_102","model":"claude-sonnet-4-6","usage":{"input_tokens":300,"cache_read_input_tokens":2000,"cache_creation_input_tokens":0,"output_tokens":150}}}"#,
        "\n",
        r#"{"type":"assistant","sessionId":"sess-resumed","requestId":"req_103","timestamp":"2026-11-30T09:05:00Z","message":{"id":"msg_103","model":"claude-sonnet-4-6","usage":{"input_tokens":400,"cache_read_input_tokens":3000,"cache_creation_input_tokens":0,"output_tokens":200}}}"#,
        "\n"
    );

    fs::write(&orig_file, orig_content).unwrap();
    fs::write(&resumed_file, resumed_content).unwrap();

    let config = UsageLedgerConfig::new(&home, Some(data));
    let mut ledger = UsageLedger::open(config.clone());
    ledger.scan().unwrap();

    let now = parse_utc("2026-11-30T12:00:00Z");
    let snap = ledger.snapshot_at(now);

    // Must count 3 unique messages (NOT 5!):
    //   msg_101: in=500, cr=1000, cw=200, out=100
    //   msg_102: in=300, cr=2000, cw=0,   out=150 (max across both files)
    //   msg_103: in=400, cr=3000, cw=0,   out=200
    //   Totals:  in=1200, cr=6000, cw=200, out=450 -> total=7850
    assert_eq!(snap.today.totals.event_count, 3);
    assert_eq!(snap.today.totals.input_tokens, 1200);
    assert_eq!(snap.today.totals.cache_read_tokens, 6000);
    assert_eq!(snap.today.totals.cache_write_tokens, 200);
    assert_eq!(snap.today.totals.output_tokens, 450);
    assert_eq!(snap.today.totals.total_tokens, 7850);
    assert_eq!(ledger.events().len(), 3);

    // Deleting the original transcript while keeping the resumed copy must preserve all usage.
    fs::remove_file(&orig_file).unwrap();
    let mut reopened = UsageLedger::open(config);
    let after_delete = reopened.scan().unwrap();
    assert_eq!(after_delete.files_pruned, 1);

    let snap_after = reopened.snapshot_at(now);
    assert_eq!(snap_after.today.totals.event_count, 3);
    assert_eq!(snap_after.today.totals.input_tokens, 1200);
    assert_eq!(snap_after.today.totals.cache_read_tokens, 6000);
    assert_eq!(snap_after.today.totals.cache_write_tokens, 200);
    assert_eq!(snap_after.today.totals.output_tokens, 450);
    assert_eq!(snap_after.today.totals.total_tokens, 7850);
}

#[test]
fn codex_counter_reset_and_last_token_usage_only_events() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let codex_file = home
        .join(".codex")
        .join("sessions")
        .join("2026")
        .join("11")
        .join("30")
        .join("reset-and-last-only.jsonl");
    fs::create_dir_all(codex_file.parent().unwrap()).unwrap();

    let lines = concat!(
        r#"{"timestamp":"2026-11-30T10:00:00Z","type":"session_meta","payload":{"id":"codex-reset","model":"gpt-5.4"}}"#,
        "\n",
        // Event 1: cumulative total = 1000 in (200 cached), 200 out (50 reasoning) -> total 1200
        r#"{"timestamp":"2026-11-30T10:01:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":200,"output_tokens":200,"reasoning_output_tokens":50,"total_tokens":1200},"last_token_usage":{"input_tokens":1000,"cached_input_tokens":200,"output_tokens":200,"reasoning_output_tokens":50,"total_tokens":1200}}}}"#,
        "\n",
        // Event 2: cumulative total resets downward (400 < 1000) -> falls back to last_token_usage (300 in / 100 cached, 60 out / 10 reasoning)
        r#"{"timestamp":"2026-11-30T10:02:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":400,"cached_input_tokens":100,"output_tokens":60,"reasoning_output_tokens":10,"total_tokens":460},"last_token_usage":{"input_tokens":300,"cached_input_tokens":100,"output_tokens":60,"reasoning_output_tokens":10,"total_tokens":360}}}}"#,
        "\n",
        // Event 3: only last_token_usage present (no total_token_usage) -> 200 in (50 cached), 40 out (0 reasoning)
        r#"{"timestamp":"2026-11-30T10:03:00Z","type":"token_count","info":{"last_token_usage":{"input_tokens":200,"cached_input_tokens":50,"output_tokens":40,"reasoning_output_tokens":0,"total_tokens":240}}}"#,
        "\n"
    );
    fs::write(&codex_file, lines).unwrap();

    let mut ledger = UsageLedger::in_memory(UsageLedgerConfig::new(&home, None));
    let stats = ledger.scan().unwrap();
    assert_eq!(stats.events_added, 3);

    let snap = ledger.snapshot_at(parse_utc("2026-11-30T12:00:00Z"));
    // Event 1: in=800, cr=200, out=150, reas=50
    // Event 2: in=200, cr=100, out=50,  reas=10
    // Event 3: in=150, cr=50,  out=40,  reas=0
    // Sum:     in=1150, cr=350, out=240, reas=60 -> total=1800
    assert_eq!(snap.today.totals.event_count, 3);
    assert_eq!(snap.today.totals.input_tokens, 1150);
    assert_eq!(snap.today.totals.cache_read_tokens, 350);
    assert_eq!(snap.today.totals.output_tokens, 240);
    assert_eq!(snap.today.totals.reasoning_tokens, 60);
    assert_eq!(snap.today.totals.total_tokens, 1800);
}

#[test]
fn inode_replacement_resets_cursor_even_when_new_file_is_larger() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let claude_file = home
        .join(".claude")
        .join("projects")
        .join("inode-proj")
        .join("sess.jsonl");
    fs::create_dir_all(claude_file.parent().unwrap()).unwrap();

    let first = concat!(
        r#"{"type":"assistant","sessionId":"s-old","timestamp":"2026-11-30T10:00:00Z","message":{"id":"m-old","model":"claude-haiku-4-5","usage":{"input_tokens":100,"output_tokens":50}}}"#,
        "\n"
    );
    fs::write(&claude_file, first).unwrap();

    let mut ledger = UsageLedger::in_memory(UsageLedgerConfig::new(&home, None));
    ledger.scan().unwrap();
    let now = parse_utc("2026-11-30T12:00:00Z");
    assert_eq!(ledger.snapshot_at(now).today.totals.total_tokens, 150);

    // Replace via atomic temp-file rename (guaranteed distinct inode on Unix) with a larger file
    // sharing the same prefix length or completely new records.
    let replacement_tmp = claude_file.with_extension("jsonl.new");
    let second = concat!(
        r#"{"type":"assistant","sessionId":"s-new","timestamp":"2026-11-30T10:05:00Z","message":{"id":"m-new-1","model":"claude-haiku-4-5","usage":{"input_tokens":200,"output_tokens":100}}}"#,
        "\n",
        r#"{"type":"assistant","sessionId":"s-new","timestamp":"2026-11-30T10:06:00Z","message":{"id":"m-new-2","model":"claude-haiku-4-5","usage":{"input_tokens":300,"output_tokens":100}}}"#,
        "\n"
    );
    fs::write(&replacement_tmp, second).unwrap();
    fs::rename(&replacement_tmp, &claude_file).unwrap();

    let stats = ledger.scan().unwrap();
    assert_eq!(stats.files_reset_rotated, 1);
    assert_eq!(stats.events_added, 2);
    let snap = ledger.snapshot_at(now);
    assert_eq!(snap.today.totals.event_count, 2);
    assert_eq!(snap.today.totals.total_tokens, 700);
    assert_eq!(snap.today.by_session[0].session_id, "s-new");
}

#[cfg(unix)]
#[test]
fn symlink_escape_and_directory_loop_are_skipped_safely() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let project_dir = home.join(".claude").join("projects").join("sym-proj");
    fs::create_dir_all(&project_dir).unwrap();

    // Valid in-root log file.
    let inside_file = project_dir.join("inside.jsonl");
    fs::write(
        &inside_file,
        concat!(
            r#"{"type":"assistant","sessionId":"s-in","timestamp":"2026-11-30T10:00:00Z","message":{"id":"m-in","model":"claude-haiku-4-5","usage":{"input_tokens":100,"output_tokens":25}}}"#,
            "\n"
        ),
    )
    .unwrap();

    // Out-of-root secret/unrelated JSONL file targeted via symlink inside the root.
    let outside_file = tmp.path().join("outside.jsonl");
    fs::write(
        &outside_file,
        concat!(
            r#"{"type":"assistant","sessionId":"s-out","timestamp":"2026-11-30T10:00:00Z","message":{"id":"m-out","model":"claude-haiku-4-5","usage":{"input_tokens":9999,"output_tokens":9999}}}"#,
            "\n"
        ),
    )
    .unwrap();
    symlink(&outside_file, project_dir.join("escape.jsonl")).unwrap();

    // Directory symlink loop pointing back to parent projects dir.
    symlink(
        home.join(".claude").join("projects"),
        project_dir.join("loop-dir"),
    )
    .unwrap();

    let mut ledger = UsageLedger::in_memory(UsageLedgerConfig::new(&home, None));
    let stats = ledger.scan().unwrap();
    assert_eq!(stats.files_discovered, 1);
    assert_eq!(stats.events_added, 1);
    assert_eq!(
        ledger
            .snapshot_at(parse_utc("2026-11-30T12:00:00Z"))
            .today
            .totals
            .total_tokens,
        125
    );
}

#[test]
fn custom_local_day_start_boundary_for_today_window() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let mut ledger = UsageLedger::in_memory(UsageLedgerConfig::new(&home, None));

    // 2026-11-30T01:00:00+09:00 (KST) == 2026-11-29T16:00:00Z (UTC).
    ledger.record_event(UsageEvent {
        provider: UsageProvider::Codex,
        model: "gpt-5.4".into(),
        session_id: "sess-kst".into(),
        dedup_key: None,
        timestamp: Some(parse_utc("2026-11-29T16:00:00Z")),
        tokens: TokenCounts {
            input_tokens: 500,
            output_tokens: 100,
            ..Default::default()
        },
        reported_cost_usd: None,
        accepted: true,
        credential_header_id: None,
    });

    // Current time: 2026-11-30T10:00:00+09:00 == 2026-11-30T01:00:00Z.
    let now = parse_utc("2026-11-30T01:00:00Z");
    // Under UTC midnight (2026-11-30T00:00:00Z), the event was yesterday.
    assert_eq!(ledger.snapshot_at(now).today.totals.event_count, 0);

    // Under KST midnight (2026-11-29T15:00:00Z), the event is today.
    let kst_midnight = parse_utc("2026-11-29T15:00:00Z");
    let snap = ledger.snapshot_at_with_day_start(now, kst_midnight);
    assert_eq!(snap.today.totals.event_count, 1);
    assert_eq!(snap.today.totals.total_tokens, 600);
    assert_eq!(
        ledger.bucket_at_with_day_start(UsageWindow::Today, now, kst_midnight),
        snap.today
    );
}

#[test]
fn forked_and_subagent_codex_rollouts_suppress_copied_burst_and_keep_child_session_id() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    let sessions_dir = home
        .join(".codex")
        .join("sessions")
        .join("2026")
        .join("11")
        .join("30");
    fs::create_dir_all(&sessions_dir).unwrap();

    // Parent rollout from 2 days ago (outside "today") with 1000 in (400 cached), 250 out (100 reasoning).
    let parent_file = sessions_dir.join("001-parent.jsonl");
    fs::write(
        &parent_file,
        concat!(
            r#"{"timestamp":"2026-11-28T10:00:00.000Z","type":"session_meta","payload":{"id":"codex-parent","model":"gpt-5.4"}}"#,
            "\n",
            r#"{"timestamp":"2026-11-28T10:01:00.000Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":400,"output_tokens":250,"reasoning_output_tokens":100,"total_tokens":1250},"last_token_usage":{"input_tokens":1000,"cached_input_tokens":400,"output_tokens":250,"reasoning_output_tokens":100,"total_tokens":1250}}}}"#,
            "\n"
        ),
    )
    .unwrap();

    // Forked rollout created today (forked_from_id = "codex-parent"):
    // - First session_meta sets child session id "codex-fork-child"
    // - Copied ancestor session_meta ("codex-parent") must NOT overwrite child session_id
    // - Copied token_count burst re-stamped within <1s of fork must NOT be emitted,
    //   but MUST advance last_codex_totals so the child's first real turn (at +5s) only
    //   emits its own delta (500 in / 300 cached, 100 out / 20 reasoning = 600 total)!
    let fork_file = sessions_dir.join("002-fork.jsonl");
    fs::write(
        &fork_file,
        concat!(
            r#"{"timestamp":"2026-11-30T10:00:00.000Z","type":"session_meta","payload":{"id":"codex-fork-child","forked_from_id":"codex-parent","model":"gpt-5.4"}}"#,
            "\n",
            r#"{"timestamp":"2026-11-30T10:00:00.010Z","type":"session_meta","payload":{"id":"codex-parent","model":"gpt-5.4"}}"#,
            "\n",
            r#"{"timestamp":"2026-11-30T10:00:00.020Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":400,"output_tokens":250,"reasoning_output_tokens":100,"total_tokens":1250},"last_token_usage":{"input_tokens":1000,"cached_input_tokens":400,"output_tokens":250,"reasoning_output_tokens":100,"total_tokens":1250}}}}"#,
            "\n",
            r#"{"timestamp":"2026-11-30T10:00:05.000Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1500,"cached_input_tokens":700,"output_tokens":350,"reasoning_output_tokens":120,"total_tokens":1850},"last_token_usage":{"input_tokens":500,"cached_input_tokens":300,"output_tokens":100,"reasoning_output_tokens":20,"total_tokens":600}}}}"#,
            "\n"
        ),
    )
    .unwrap();

    // Subagent rollout (source.subagent.thread_spawn.parent_thread_id = "codex-parent")
    // with copied burst + one real subagent turn (400 in / 200 cached, 80 out / 0 reasoning = 480 total).
    let subagent_file = sessions_dir.join("003-subagent.jsonl");
    fs::write(
        &subagent_file,
        concat!(
            r#"{"timestamp":"2026-11-30T11:00:00.000Z","type":"session_meta","payload":{"id":"codex-subagent-child","model":"gpt-5.4-mini","source":{"subagent":{"thread_spawn":{"parent_thread_id":"codex-parent"}}}}}"#,
            "\n",
            r#"{"timestamp":"2026-11-30T11:00:00.015Z","type":"session_meta","payload":{"id":"codex-parent","model":"gpt-5.4"}}"#,
            "\n",
            r#"{"timestamp":"2026-11-30T11:00:00.025Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":400,"output_tokens":250,"reasoning_output_tokens":100,"total_tokens":1250}}}}"#,
            "\n",
            r#"{"timestamp":"2026-11-30T11:00:03.000Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1400,"cached_input_tokens":600,"output_tokens":330,"reasoning_output_tokens":100,"total_tokens":1730}}}}"#,
            "\n"
        ),
    )
    .unwrap();

    let mut ledger = UsageLedger::open(UsageLedgerConfig::new(&home, Some(data)));
    let stats = ledger.scan().unwrap();
    // 1 parent event + 1 fork child event + 1 subagent child event = 3 (copied bursts suppressed!)
    assert_eq!(stats.events_added, 3);

    let now = parse_utc("2026-11-30T12:00:00Z");
    let snap = ledger.snapshot_at(now);

    // Today must contain ONLY the fork child (600) + subagent child (480) = 1080 total!
    // Parent's 1250 tokens from 2 days ago MUST NOT leak into today!
    assert_eq!(snap.today.totals.event_count, 2);
    assert_eq!(snap.today.totals.total_tokens, 600 + 480);

    // Both children kept their own session_id (NOT overwritten by ancestor "codex-parent").
    let fork_sess = snap
        .today
        .by_session
        .iter()
        .find(|s| s.session_id == "codex-fork-child")
        .expect("fork child kept its own session_id");
    assert_eq!(fork_sess.aggregate.input_tokens, 200);
    assert_eq!(fork_sess.aggregate.cache_read_tokens, 300);
    assert_eq!(fork_sess.aggregate.output_tokens, 80);
    assert_eq!(fork_sess.aggregate.reasoning_tokens, 20);
    assert_eq!(fork_sess.aggregate.total_tokens, 600);

    let sub_sess = snap
        .today
        .by_session
        .iter()
        .find(|s| s.session_id == "codex-subagent-child")
        .expect("subagent child kept its own session_id");
    assert_eq!(sub_sess.aggregate.input_tokens, 200);
    assert_eq!(sub_sess.aggregate.cache_read_tokens, 200);
    assert_eq!(sub_sess.aggregate.output_tokens, 80);
    assert_eq!(sub_sess.aggregate.reasoning_tokens, 0);
    assert_eq!(sub_sess.aggregate.total_tokens, 480);

    // All-time total = parent (1250) + fork (600) + subagent (480) = 2330 (no double counting!).
    assert_eq!(snap.all.totals.event_count, 3);
    assert_eq!(snap.all.totals.total_tokens, 1250 + 600 + 480);
}

#[test]
fn quarter_90d_window_boundaries_and_wire_round_trip() {
    let now = parse_utc("2026-12-01T12:00:00Z");
    // Exactly 90 days before 2026-12-01T12:00:00Z is 2026-09-02T12:00:00Z.
    let at_90d = parse_utc("2026-09-02T12:00:00Z");
    let before_90d = parse_utc("2026-09-02T11:59:59Z");
    let in_45d = parse_utc("2026-10-17T12:00:00Z");

    assert!(window_contains(UsageWindow::Quarter90d, Some(at_90d), now));
    assert!(!window_contains(
        UsageWindow::Quarter90d,
        Some(before_90d),
        now
    ));
    assert!(!window_contains(UsageWindow::Month30d, Some(in_45d), now));
    assert!(window_contains(UsageWindow::Quarter90d, Some(in_45d), now));

    let tokens = TokenCounts {
        input_tokens: 1_000,
        cache_read_tokens: 500,
        output_tokens: 200,
        ..Default::default()
    };
    let events = vec![
        UsageEvent {
            provider: UsageProvider::Codex,
            model: "gpt-5.4".to_owned(),
            session_id: "s-45d".to_owned(),
            dedup_key: None,
            timestamp: Some(in_45d),
            tokens,
            reported_cost_usd: None,
            accepted: true,
            credential_header_id: None,
        },
        UsageEvent {
            provider: UsageProvider::Claude,
            model: "claude-sonnet-4-6".to_owned(),
            session_id: "s-at90d".to_owned(),
            dedup_key: None,
            timestamp: Some(at_90d),
            tokens,
            reported_cost_usd: None,
            accepted: true,
            credential_header_id: None,
        },
        UsageEvent {
            provider: UsageProvider::Gemini,
            model: "gemini-2.5-pro".to_owned(),
            session_id: "s-before90d".to_owned(),
            dedup_key: None,
            timestamp: Some(before_90d),
            tokens,
            reported_cost_usd: None,
            accepted: true,
            credential_header_id: None,
        },
    ];

    let snap = build_snapshot(&events, now);
    assert_eq!(snap.today.totals.event_count, 0);
    assert_eq!(snap.week_7d.totals.event_count, 0);
    assert_eq!(snap.month_30d.totals.event_count, 0);
    assert_eq!(snap.quarter_90d.totals.event_count, 2);
    assert_eq!(snap.all.totals.event_count, 3);

    // Wire conversion populates quarter90d and survives JSON round-trip cleanly.
    let wire = to_wire_snapshot(&snap);
    let q90 = wire.quarter_90d.as_ref().expect("wire quarter90d present");
    assert_eq!(q90.window, goat2_contracts::UsageLedgerWindow::Quarter90d);
    assert_eq!(q90.totals.event_count, 2);

    let json = serde_json::to_string(&wire).expect("serialize wire snapshot");
    assert!(json.contains("\"quarter90d\""));
    let decoded: goat2_contracts::UsageLedgerSnapshot =
        serde_json::from_str(&json).expect("deserialize wire snapshot");
    assert_eq!(decoded, wire);
}

#[test]
fn scans_gemini_antigravity_opencode_json_sqlite_and_cursor_logs() {
    use rusqlite::Connection;

    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");

    // 1. Gemini CLI: chat JSON under tmp/<hash>/chats/*.json + JSONL under sessions/ + unrelated settings.json.
    let gemini_chats = home
        .join(".gemini")
        .join("tmp")
        .join("proj-a")
        .join("chats");
    let gemini_sessions = home.join(".gemini").join("sessions");
    fs::create_dir_all(&gemini_chats).unwrap();
    fs::create_dir_all(&gemini_sessions).unwrap();
    fs::write(
        home.join(".gemini").join("settings.json"),
        r#"{"theme":"dark"}"#,
    )
    .unwrap();
    fs::write(
        gemini_chats.join("chat-001.json"),
        r#"{
            "sessionId": "gem-chat-1",
            "messages": [
                {"id": "u1", "type": "user", "content": "hi"},
                {
                    "id": "m1",
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": "2026-11-30T10:00:00Z",
                    "tokens": {"input": 1000, "cached": 400, "output": 200, "thoughts": 80}
                },
                {
                    "id": "m1",
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": "2026-11-30T10:00:05Z",
                    "tokens": {"input": 1000, "cached": 400, "output": 250, "thoughts": 100}
                }
            ]
        }"#,
    )
    .unwrap();
    fs::write(
        gemini_sessions.join("gem-run.jsonl"),
        concat!(
            r#"{"id":"m2","sessionId":"gem-jsonl-1","model":"gemini-2.5-flash","timestamp":"2026-11-30T10:10:00Z","usageMetadata":{"promptTokenCount":500,"cachedContentTokenCount":100,"candidatesTokenCount":120,"thoughtsTokenCount":30}}"#,
            "\n"
        ),
    )
    .unwrap();

    // 2. Antigravity: both ~/.antigravity/*.jsonl AND ~/.gemini/antigravity/*.jsonl (must stay Antigravity, not Gemini!).
    let ag_primary = home.join(".antigravity").join("logs");
    let ag_secondary = home.join(".gemini").join("antigravity");
    fs::create_dir_all(&ag_primary).unwrap();
    fs::create_dir_all(&ag_secondary).unwrap();
    fs::write(
        ag_primary.join("run.jsonl"),
        concat!(
            r#"{"id":"ag-1","conversationId":"conv-1","model":"gemini-3-pro","timestamp":"2026-11-30T10:15:00Z","usage":{"inputTokens":300,"cacheReadTokens":100,"outputTokens":80,"reasoningTokens":20}}"#,
            "\n",
            r#"{"id":"ag-1","conversationId":"conv-1","model":"gemini-3-pro","timestamp":"2026-11-30T10:15:02Z","usage":{"inputTokens":300,"cacheReadTokens":100,"outputTokens":120,"reasoningTokens":40}}"#,
            "\n"
        ),
    )
    .unwrap();
    fs::write(
        ag_secondary.join("extra.jsonl"),
        concat!(
            r#"{"id":"ag-2","sessionId":"conv-2","model":"claude-sonnet-4-6","timestamp":"2026-11-30T10:16:00Z","tokenUsage":{"input_tokens":200,"output_tokens":50},"reportedCostUsd":0.012}"#,
            "\n"
        ),
    )
    .unwrap();

    // 3. OpenCode: real SQLite opencode.db + legacy JSON under storage/message/**/*.json (including overlapping dedup ID!).
    let opencode_root = home.join(".local").join("share").join("opencode");
    let opencode_legacy = opencode_root.join("storage").join("message").join("ses-1");
    fs::create_dir_all(&opencode_legacy).unwrap();
    let db_path = opencode_root.join("opencode.db");
    {
        let conn = Connection::open(&db_path).expect("create opencode.db");
        conn.execute(
            "CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT)",
            [],
        )
        .unwrap();
        // Paid model with cost=0 -> reported_cost_usd ignored (None), estimated from pricing catalog!
        conn.execute(
            "INSERT INTO message (id, session_id, time_created, data) VALUES (?1, ?2, ?3, ?4)",
            (
                "oc-paid-1",
                "oc-sess-1",
                1_796_034_000_000i64,
                r#"{"id":"oc-paid-1","role":"assistant","model":{"id":"gpt-5.4","providerID":"openai"},"tokens":{"input":1000,"output":200,"reasoning":50,"cache":{"read":500,"write":100}},"cost":0,"time":{"created":1796034000000}}"#,
            ),
        )
        .unwrap();
        // Free OpenCode gateway model ending in -free with cost=0 -> reported_cost_usd = Some(0.0)!
        conn.execute(
            "INSERT INTO message (id, session_id, time_created, data) VALUES (?1, ?2, ?3, ?4)",
            (
                "oc-free-1",
                "oc-sess-1",
                1_796_034_060_000i64,
                r#"{"id":"oc-free-1","role":"assistant","modelID":"qwen-coder-free","providerID":"opencode","tokens":{"input":400,"output":100,"reasoning":0,"cache":{"read":0,"write":0}},"cost":0}"#,
            ),
        )
        .unwrap();
        // User role row -> must be ignored.
        conn.execute(
            "INSERT INTO message (id, session_id, time_created, data) VALUES (?1, ?2, ?3, ?4)",
            (
                "oc-user-1",
                "oc-sess-1",
                1_796_034_070_000i64,
                r#"{"id":"oc-user-1","role":"user","modelID":"gpt-5.4","tokens":{"input":9999,"output":0}}"#,
            ),
        )
        .unwrap();
    }
    // Legacy JSON: one duplicate of oc-paid-1 (must deduplicate!) and one distinct legacy message with explicit positive cost.
    fs::write(
        opencode_legacy.join("oc-paid-1.json"),
        r#"{"id":"oc-paid-1","sessionID":"oc-sess-1","role":"assistant","modelID":"gpt-5.4","providerID":"openai","tokens":{"input":1000,"output":200,"reasoning":50,"cache":{"read":500,"write":100}},"cost":0,"time":{"created":1796034000000}}"#,
    )
    .unwrap();
    fs::write(
        opencode_legacy.join("oc-legacy-2.json"),
        r#"{"id":"oc-legacy-2","sessionID":"oc-sess-2","role":"assistant","modelID":"claude-sonnet-4-6","providerID":"anthropic","tokens":{"input":500,"output":150,"reasoning":0,"cache":{"read":200,"write":50}},"cost":0.025,"time":{"created":"2026-11-30T10:20:00Z"}}"#,
    )
    .unwrap();

    // 4. Cursor: usage/**/*.jsonl, sessions/**/*.jsonl, direct .jsonl (and ignored extensions/*.jsonl).
    let cursor_root = home.join(".cursor");
    fs::create_dir_all(cursor_root.join("usage")).unwrap();
    fs::create_dir_all(cursor_root.join("sessions")).unwrap();
    fs::create_dir_all(cursor_root.join("extensions").join("some-ext")).unwrap();
    fs::write(
        cursor_root.join("usage").join("events.jsonl"),
        concat!(
            r#"{"id":"cur-1","sessionId":"cur-s1","model":"claude-sonnet-4-6","timestamp":"2026-11-30T10:30:00Z","inputTokens":600,"cacheReadTokens":300,"cacheWriteTokens":100,"outputTokens":150,"reasoningTokens":25,"costUsd":0.015}"#,
            "\n"
        ),
    )
    .unwrap();
    fs::write(
        cursor_root.join("sessions").join("s2.jsonl"),
        concat!(
            r#"{"requestId":"cur-2","session_id":"cur-s2","model":"gpt-5.4-mini","timestamp":"2026-11-30T10:31:00Z","input_tokens":400,"output_tokens":100}"#,
            "\n"
        ),
    )
    .unwrap();
    fs::write(
        cursor_root
            .join("extensions")
            .join("some-ext")
            .join("ignored.jsonl"),
        r#"{"inputTokens":99999,"outputTokens":99999,"model":"gpt-5.4"}"#,
    )
    .unwrap();

    let mut ledger = UsageLedger::open(UsageLedgerConfig::new(&home, Some(data)));
    let stats = ledger.scan().expect("scan all providers");
    assert_eq!(stats.files_discovered, 9); // 2 gemini + 2 ag + 1 oc db + 2 oc json + 2 cursor
    assert_eq!(stats.files_scanned, 9);

    // Second scan with no changes skips every file (including SQLite DB and JSON files!).
    let stats2 = ledger.scan().expect("second scan");
    assert_eq!(stats2.files_skipped_unchanged, 9);
    assert_eq!(stats2.files_scanned, 0);
    assert_eq!(stats2.bytes_read, 0);

    let now = parse_utc("2026-11-30T12:00:00Z");
    let snap = ledger.snapshot_at(now);

    // Verify Gemini:
    //   m1 (merged max): input=1000-400=600, cached=400, output=250, thoughts=100 (total=1350)
    //   m2: input=500-100=400, cached=100, output=120, thoughts=30 (total=650)
    let gem = snap
        .all
        .by_provider
        .iter()
        .find(|r| r.provider == UsageProvider::Gemini)
        .expect("gemini row");
    assert_eq!(gem.aggregate.event_count, 2);
    assert_eq!(gem.aggregate.input_tokens, 1000);
    assert_eq!(gem.aggregate.cache_read_tokens, 500);
    assert_eq!(gem.aggregate.output_tokens, 370);
    assert_eq!(gem.aggregate.reasoning_tokens, 130);
    assert_eq!(gem.aggregate.total_tokens, 2000);

    // Verify Antigravity: ag-1 (deduped max: 300/100/120/40) + ag-2 (200/0/50/0, reported=0.012)
    let ag = snap
        .all
        .by_provider
        .iter()
        .find(|r| r.provider == UsageProvider::Antigravity)
        .expect("antigravity row");
    assert_eq!(ag.aggregate.event_count, 2);
    assert_eq!(ag.aggregate.input_tokens, 500);
    assert_eq!(ag.aggregate.cache_read_tokens, 100);
    assert_eq!(ag.aggregate.output_tokens, 170);
    assert_eq!(ag.aggregate.reasoning_tokens, 40);
    assert_approx(ag.aggregate.reported_cost_usd.unwrap(), 0.012);

    // Verify OpenCode: 3 unique logical events (oc-paid-1 deduped across DB + JSON, oc-free-1, oc-legacy-2)
    let oc = snap
        .all
        .by_provider
        .iter()
        .find(|r| r.provider == UsageProvider::OpenCode)
        .expect("opencode row");
    assert_eq!(oc.aggregate.event_count, 3);
    assert_eq!(oc.aggregate.input_tokens, 1000 + 400 + 500);
    assert_eq!(oc.aggregate.cache_read_tokens, 500 + 200);
    assert_eq!(oc.aggregate.cache_write_tokens, 100 + 50);
    assert_eq!(oc.aggregate.output_tokens, 200 + 100 + 150);
    assert_eq!(oc.aggregate.reasoning_tokens, 50);
    // Reported cost: oc-free-1 (0.0) + oc-legacy-2 (0.025) = 0.025; oc-paid-1 (cost=0) ignored -> priced via catalog!
    assert_approx(oc.aggregate.reported_cost_usd.unwrap(), 0.025);
    assert_eq!(oc.aggregate.priced_event_count, 3);
    assert_eq!(oc.aggregate.unpriced_event_count, 0);

    // Verify Cursor: cur-1 + cur-2 (extensions/ignored.jsonl NOT included!)
    let cur = snap
        .all
        .by_provider
        .iter()
        .find(|r| r.provider == UsageProvider::Cursor)
        .expect("cursor row");
    assert_eq!(cur.aggregate.event_count, 2);
    assert_eq!(cur.aggregate.input_tokens, 1000);
    assert_eq!(cur.aggregate.cache_read_tokens, 300);
    assert_eq!(cur.aggregate.cache_write_tokens, 100);
    assert_eq!(cur.aggregate.output_tokens, 250);
    assert_eq!(cur.aggregate.reasoning_tokens, 25);
    assert_approx(cur.aggregate.reported_cost_usd.unwrap(), 0.015);

    // Verify wire snapshot maps all new providers accurately.
    let wire = to_wire_snapshot(&snap);
    let wire_providers: std::collections::HashSet<&str> = wire
        .all
        .by_provider
        .iter()
        .map(|r| r.provider.as_str())
        .collect();
    assert!(wire_providers.contains("gemini"));
    assert!(wire_providers.contains("antigravity"));
    assert!(wire_providers.contains("opencode"));
    assert!(wire_providers.contains("cursor"));
}

#[test]
fn new_provider_scanners_are_fail_safe_on_corrupt_files_and_escaping_symlinks() {
    use rusqlite::Connection;

    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();

    // Corrupt Gemini chat JSON + truncated JSONL.
    let gem_chats = home.join(".gemini").join("tmp").join("x").join("chats");
    fs::create_dir_all(&gem_chats).unwrap();
    fs::write(gem_chats.join("corrupt.json"), "{not-valid-json").unwrap();
    fs::write(
        home.join(".gemini").join("truncated.jsonl"),
        "{\"id\":\"partial\"",
    )
    .unwrap();

    // OpenCode: non-SQLite garbage `.db`, valid SQLite DB without `message` table, and corrupt legacy JSON.
    let oc_root = home.join(".local").join("share").join("opencode");
    let oc_legacy = oc_root.join("storage").join("message");
    fs::create_dir_all(&oc_legacy).unwrap();
    fs::write(
        oc_root.join("opencode-corrupt.db"),
        b"not a sqlite database at all",
    )
    .unwrap();
    {
        let conn = Connection::open(oc_root.join("opencode-notable.db")).unwrap();
        conn.execute("CREATE TABLE unrelated (id INTEGER)", [])
            .unwrap();
    }
    fs::write(oc_legacy.join("broken.json"), "{{{").unwrap();

    // Cursor: one valid line alongside one corrupt line.
    let cursor_usage = home.join(".cursor").join("usage");
    fs::create_dir_all(&cursor_usage).unwrap();
    fs::write(
        cursor_usage.join("mixed.jsonl"),
        concat!(
            "this is corrupt json\n",
            r#"{"id":"ok-1","model":"gpt-5.4","timestamp":"2026-11-30T10:00:00Z","inputTokens":100,"outputTokens":50}"#,
            "\n"
        ),
    )
    .unwrap();

    // Symlinks escaping provider roots must be ignored on Unix.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let secret_jsonl = outside.join("secret.jsonl");
        fs::write(
            &secret_jsonl,
            r#"{"id":"escaped","model":"gpt-5.4","inputTokens":99999,"outputTokens":1}"#,
        )
        .unwrap();
        let _ = symlink(&secret_jsonl, cursor_usage.join("escape.jsonl"));
        let _ = symlink(&secret_jsonl, home.join(".gemini").join("escape.jsonl"));
        let secret_json = outside.join("secret.json");
        fs::write(
            &secret_json,
            r#"{"id":"escaped-oc","role":"assistant","modelID":"gpt-5.4","tokens":{"input":99999,"output":1}}"#,
        )
        .unwrap();
        let _ = symlink(&secret_json, oc_legacy.join("escape.json"));
    }

    let mut ledger = UsageLedger::in_memory(UsageLedgerConfig::new(&home, None));
    let stats = ledger.scan_without_save();
    assert!(stats.malformed_lines_skipped >= 3);

    // Valid Cursor event still scanned cleanly despite corrupt neighbors across all providers!
    let snap = ledger.snapshot_at(parse_utc("2026-11-30T12:00:00Z"));
    assert_eq!(snap.all.totals.event_count, 1);
    assert_eq!(snap.all.totals.total_tokens, 150);
    assert_eq!(snap.all.by_provider[0].provider, UsageProvider::Cursor);
}

#[tokio::test]
async fn pricing_catalog_remote_refresh_cache_ttl_corrupt_fallback_and_service_overrides() {
    use std::collections::BTreeMap;
    use std::time::Duration;

    struct StaticFetcher(Result<String, String>);
    impl PricingFetcher for StaticFetcher {
        fn fetch(&self, _url: &str) -> Result<String, String> {
            self.0.clone()
        }
    }

    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    fs::create_dir_all(&data).unwrap();

    // Seed a corrupt cache file -> must fall back cleanly to pinned offline defaults.
    let cache_path = data.join("usage-pricing-cache.json");
    fs::write(&cache_path, "corrupt-pricing-cache").unwrap();

    // Seed a Cursor log referencing both a pinned model (gpt-5.4) and a newly-added LiteLLM model.
    let cursor_usage = home.join(".cursor").join("usage");
    fs::create_dir_all(&cursor_usage).unwrap();
    let now_ts = Utc::now().to_rfc3339();
    fs::write(
        cursor_usage.join("pricing.jsonl"),
        format!(
            "{{\"id\":\"p1\",\"model\":\"gpt-5.4\",\"timestamp\":\"{now_ts}\",\"inputTokens\":1000000,\"outputTokens\":0}}\n\
             {{\"id\":\"p2\",\"model\":\"future-litellm-model\",\"timestamp\":\"{now_ts}\",\"inputTokens\":1000000,\"outputTokens\":0}}\n"
        ),
    )
    .unwrap();

    let cfg = UsageLedgerConfig::new(&home, Some(data.clone()));
    let service = UsageLedgerService::with_refresh_interval(cfg.clone(), Duration::from_secs(60));

    // Corrupt cache ignored -> pinned defaults apply: gpt-5.4 = $2.50, future-litellm-model unpriced.
    let initial_status = service.pricing_status();
    assert!(initial_status.pinned_models > 40);
    assert_eq!(initial_status.cached_models, 0);
    assert!(initial_status.cache_stale);

    let snap1 = service.query(true).await;
    assert_approx(snap1.all.totals.effective_cost_usd, 2.50);
    assert_eq!(snap1.all.totals.priced_event_count, 1);
    assert_eq!(snap1.all.totals.unpriced_event_count, 1);

    // Refresh remote LiteLLM catalog -> persists atomically to cache_path and updates snapshot!
    let fetcher = StaticFetcher(Ok(r#"{
        "gpt-5.4": { "input_cost_per_token": 0.000004, "output_cost_per_token": 0.000020 },
        "future-litellm-model": { "input_cost_per_token": 0.0000015, "output_cost_per_token": 0.000006 }
    }"#
    .to_owned()));
    let refreshed = service
        .refresh_pricing_with("https://example.invalid/litellm.json", &fetcher)
        .expect("remote refresh succeeds");
    assert_eq!(refreshed, 2);

    let loaded_cache = PricingCacheFile::load(&cache_path).expect("persisted cache loads");
    assert!(loaded_cache.is_fresh(Utc::now(), Duration::from_secs(3600)));
    assert!(!loaded_cache.is_fresh(
        loaded_cache.fetched_at + chrono::Duration::hours(25),
        Duration::from_secs(24 * 3600)
    ));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&cache_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let post_refresh_status = service.pricing_status();
    assert_eq!(post_refresh_status.cached_models, 2);
    assert!(!post_refresh_status.cache_stale);

    // Snapshot immediately reflects refreshed prices: $4.00 + $1.50 = $5.50.
    let snap2 = service.snapshot();
    assert_approx(snap2.all.totals.effective_cost_usd, 5.50);
    assert_eq!(snap2.all.totals.priced_event_count, 2);
    assert_eq!(snap2.all.totals.unpriced_event_count, 0);

    // Set per-host override for gpt-5.4 ($10.00/M) -> beats remote cache AND persists to disk!
    let mut overrides = BTreeMap::new();
    overrides.insert(
        "gpt-5.4".to_owned(),
        ModelPriceOverride {
            input_per_million: 10.0,
            output_per_million: 40.0,
            cache_read_per_million: None,
            cache_write_per_million: None,
            cache_write_1h_per_million: None,
            reasoning_per_million: None,
        },
    );
    service
        .set_pricing_overrides(overrides)
        .expect("set host override");
    let snap3 = service.snapshot();
    // $10.00 (override) + $1.50 (remote cache) = $11.50.
    assert_approx(snap3.all.totals.effective_cost_usd, 11.50);
    assert_eq!(service.pricing_status().override_models, 1);

    // Invalid override rejected without changing current snapshot.
    let mut bad = BTreeMap::new();
    bad.insert(
        "gpt-5.4".to_owned(),
        ModelPriceOverride {
            input_per_million: -5.0,
            output_per_million: 1.0,
            cache_read_per_million: None,
            cache_write_per_million: None,
            cache_write_1h_per_million: None,
            reasoning_per_million: None,
        },
    );
    assert!(service.set_pricing_overrides(bad).is_err());
    assert_approx(service.snapshot().all.totals.effective_cost_usd, 11.50);

    // Reopening a fresh ledger from the same data dir preserves both cached LiteLLM catalog AND overrides.
    let reopened = UsageLedger::open(cfg);
    assert_eq!(reopened.pricing_status().cached_models, 2);
    assert_eq!(reopened.pricing_status().override_models, 1);
    assert_approx(
        reopened
            .pricing_catalog()
            .lookup("gpt-5.4")
            .unwrap()
            .input_per_million,
        10.0,
    );

    service.shutdown();
}

#[test]
fn fleet_usage_rollup_recomputes_weighted_cache_hit_rate_handles_unreachable_and_caps_sessions() {
    use goat2_contracts::{
        MachineRef, UsageLedgerAggregate as WireAggregate, UsageLedgerBucket as WireBucket,
        UsageLedgerDailyRow as WireDailyRow, UsageLedgerModelRow as WireModelRow,
        UsageLedgerProvider as WireProvider, UsageLedgerProviderRow as WireProviderRow,
        UsageLedgerSessionRow as WireSessionRow, UsageLedgerSnapshot as WireSnapshot,
        UsageLedgerWindow as WireWindow,
    };

    fn make_agg(
        events: u64,
        input: u64,
        cache_read: u64,
        cache_write: u64,
        output: u64,
        cost: f64,
        reported: Option<f64>,
    ) -> WireAggregate {
        let total_input = input + cache_read + cache_write;
        WireAggregate {
            event_count: events,
            input_tokens: input,
            cache_read_tokens: cache_read,
            cache_write_tokens: cache_write,
            output_tokens: output,
            reasoning_tokens: 0,
            total_tokens: total_input + output,
            cache_hit_rate: if total_input == 0 {
                0.0
            } else {
                cache_read as f64 / total_input as f64
            },
            estimated_cost_usd: cost,
            reported_cost_usd: reported,
            effective_cost_usd: reported.unwrap_or(cost),
            priced_event_count: events,
            unpriced_event_count: 0,
        }
    }

    // Host A: 90% cache hit rate on small traffic (10 fresh + 90 cached = 100 input).
    let agg_a = make_agg(1, 10, 90, 0, 50, 0.01, None);
    // Host B: 10% cache hit rate on large traffic (9000 fresh + 1000 cached = 10000 input).
    let agg_b = make_agg(2, 9_000, 1_000, 0, 500, 0.25, Some(0.30));

    // Prove merge_wire_aggregates computes exact weighted ratio 1090 / 10100 (NOT naive mean 0.50!).
    let merged_agg = merge_wire_aggregates(&[&agg_a, &agg_b]);
    assert_eq!(merged_agg.event_count, 3);
    assert_eq!(merged_agg.input_tokens, 9_010);
    assert_eq!(merged_agg.cache_read_tokens, 1_090);
    assert_eq!(merged_agg.total_tokens, 10_650);
    assert_approx(merged_agg.cache_hit_rate, 1_090.0 / 10_100.0);
    assert_approx(merged_agg.estimated_cost_usd, 0.26);
    assert_approx(merged_agg.reported_cost_usd.unwrap(), 0.30);
    assert_approx(merged_agg.effective_cost_usd, 0.31);

    // Build 35 sessions on Host A and 30 sessions on Host B (5 overlapping => 60 unique > MAX_WIRE_SESSIONS=50).
    let mut sessions_a = Vec::new();
    for i in 0..35u64 {
        sessions_a.push(WireSessionRow {
            provider: WireProvider::Codex,
            session_id: format!("sess-{i:03}"),
            models: vec!["gpt-5.4".to_owned()],
            first_seen: Some(format!("2026-11-30T08:{:02}:00Z", i % 60)),
            last_seen: Some(format!("2026-11-30T09:{:02}:00Z", i % 60)),
            aggregate: agg_a.clone(),
        });
    }
    let mut sessions_b = Vec::new();
    for i in 30..60u64 {
        sessions_b.push(WireSessionRow {
            provider: WireProvider::Codex,
            session_id: format!("sess-{i:03}"),
            models: vec!["gpt-5.4-mini".to_owned()],
            first_seen: Some(format!("2026-11-30T07:{:02}:00Z", i % 60)),
            last_seen: Some(format!("2026-11-30T10:{:02}:00Z", i % 60)),
            aggregate: agg_b.clone(),
        });
    }

    let bucket_a = WireBucket {
        window: WireWindow::Quarter90d,
        totals: agg_a.clone(),
        by_provider: vec![WireProviderRow {
            provider: WireProvider::Codex,
            aggregate: agg_a.clone(),
        }],
        by_model: vec![WireModelRow {
            provider: WireProvider::Codex,
            model: "gpt-5.4".to_owned(),
            aggregate: agg_a.clone(),
        }],
        by_day: vec![WireDailyRow {
            day: "2026-11-30".to_owned(),
            provider: WireProvider::Codex,
            session_count: None,
            aggregate: agg_a.clone(),
        }],
        by_session: sessions_a,
        by_hour: Vec::new(),
    };
    let bucket_b = WireBucket {
        window: WireWindow::Quarter90d,
        totals: agg_b.clone(),
        by_provider: vec![WireProviderRow {
            provider: WireProvider::Codex,
            aggregate: agg_b.clone(),
        }],
        by_model: vec![WireModelRow {
            provider: WireProvider::Codex,
            model: "gpt-5.4-mini".to_owned(),
            aggregate: agg_b.clone(),
        }],
        by_day: vec![WireDailyRow {
            day: "2026-11-30".to_owned(),
            provider: WireProvider::Codex,
            session_count: None,
            aggregate: agg_b.clone(),
        }],
        by_session: sessions_b,
        by_hour: Vec::new(),
    };

    let make_snap = |q90: WireBucket| -> WireSnapshot {
        let mut s = empty_wire_snapshot();
        s.quarter_90d = Some(q90.clone());
        s.all = WireBucket {
            window: WireWindow::All,
            ..q90
        };
        s
    };

    let hosts = vec![
        FleetHostUsageEntry {
            host: Some("node-a".to_owned()),
            machine: MachineRef {
                node_id: "node-a".to_owned(),
                name: "Node A".to_owned(),
            },
            reachability: FleetUsageReachability::Reachable,
            error: None,
            generated_at: Some("2026-11-30T12:00:00Z".to_owned()),
            bucket: None,
            snapshot: Some(make_snap(bucket_a)),
        },
        FleetHostUsageEntry {
            host: Some("node-b".to_owned()),
            machine: MachineRef {
                node_id: "node-b".to_owned(),
                name: "Node B".to_owned(),
            },
            reachability: FleetUsageReachability::Reachable,
            error: None,
            generated_at: Some("2026-11-30T12:00:00Z".to_owned()),
            bucket: None,
            snapshot: Some(make_snap(bucket_b)),
        },
        FleetHostUsageEntry {
            host: Some("node-offline".to_owned()),
            machine: MachineRef {
                node_id: "node-offline".to_owned(),
                name: "Node Offline".to_owned(),
            },
            reachability: FleetUsageReachability::Unreachable,
            error: Some("connection refused".to_owned()),
            generated_at: None,
            bucket: None,
            snapshot: None,
        },
        FleetHostUsageEntry {
            host: Some("node-legacy".to_owned()),
            machine: MachineRef {
                node_id: "node-legacy".to_owned(),
                name: "Node Legacy".to_owned(),
            },
            reachability: FleetUsageReachability::Unsupported,
            error: Some("usage ledger RPC unavailable".to_owned()),
            generated_at: None,
            bucket: None,
            snapshot: None,
        },
    ];

    let rollup = build_fleet_rollup(
        "2026-11-30T12:00:00Z".to_owned(),
        Some(WireWindow::Quarter90d),
        hosts,
        1,
    );

    assert_eq!(rollup.reachable_hosts, 2);
    assert_eq!(rollup.unreachable_hosts, 1);
    assert_eq!(rollup.omitted_hosts, 1);
    assert_eq!(rollup.hosts.len(), 4);
    assert_eq!(rollup.hosts[2].error.as_deref(), Some("connection refused"));
    assert_eq!(
        rollup.hosts[3].reachability,
        FleetUsageReachability::Unsupported
    );

    let combined = rollup
        .combined_bucket
        .as_ref()
        .expect("combined quarter90d bucket");
    assert_eq!(combined.window, WireWindow::Quarter90d);
    assert_approx(combined.totals.cache_hit_rate, 1_090.0 / 10_100.0);
    assert_eq!(combined.by_provider.len(), 1);
    assert_eq!(combined.by_model.len(), 2);
    // Higher effective cost model (gpt-5.4-mini $0.30) sorts before gpt-5.4 ($0.01).
    assert_eq!(combined.by_model[0].model, "gpt-5.4-mini");
    assert_eq!(combined.by_model[1].model, "gpt-5.4");
    assert_eq!(combined.by_day.len(), 1);
    assert_eq!(combined.by_session.len(), MAX_WIRE_SESSIONS);
    // Most recent session (sess-059 at 10:59) sorts first!
    assert_eq!(combined.by_session[0].session_id, "sess-059");
    // Shared session sess-030 merged both models sorted & min first_seen / max last_seen!
    let shared = combined
        .by_session
        .iter()
        .find(|s| s.session_id == "sess-030")
        .expect("shared sess-030 present");
    assert_eq!(
        shared.models,
        vec!["gpt-5.4".to_owned(), "gpt-5.4-mini".to_owned()]
    );
    assert_eq!(shared.first_seen.as_deref(), Some("2026-11-30T07:30:00Z"));
    assert_eq!(shared.last_seen.as_deref(), Some("2026-11-30T10:30:00Z"));
    assert_eq!(shared.aggregate.event_count, 3);

    // Combined snapshot also preserves quarter90d.
    let combined_snap = rollup
        .combined_snapshot
        .as_ref()
        .expect("combined snapshot");
    assert_eq!(
        combined_snap
            .quarter_90d
            .as_ref()
            .unwrap()
            .totals
            .event_count,
        3
    );
}

#[test]
fn antigravity_sqlite_wal_protobuf_reads_live_wal_dedups_and_avoids_thinking_double_count() {
    use rusqlite::Connection;

    fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let mut byte = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if v == 0 {
                break;
            }
        }
    }

    fn encode_varint_field(field_num: u32, val: u64, out: &mut Vec<u8>) {
        encode_varint(u64::from(field_num) << 3, out);
        encode_varint(val, out);
    }

    fn encode_bytes_field(field_num: u32, payload: &[u8], out: &mut Vec<u8>) {
        encode_varint((u64::from(field_num) << 3) | 2, out);
        encode_varint(payload.len() as u64, out);
        out.extend_from_slice(payload);
    }

    fn encode_timestamp(secs: i64, nanos: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        encode_varint_field(1, secs as u64, &mut buf);
        if nanos > 0 {
            encode_varint_field(2, u64::from(nanos), &mut buf);
        }
        buf
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_usage_stats(
        model_enum: u64,
        input_tokens: u64,
        total_output_tokens: u64,
        cache_write_tokens: u64,
        cache_read_tokens: u64,
        response_id: Option<&str>,
        reasoning_tokens: u64,
        response_output_tokens: u64,
    ) -> Vec<u8> {
        let mut usage = Vec::new();
        encode_varint_field(1, model_enum, &mut usage);
        encode_varint_field(2, input_tokens, &mut usage);
        encode_varint_field(3, total_output_tokens, &mut usage);
        encode_varint_field(4, cache_write_tokens, &mut usage);
        encode_varint_field(5, cache_read_tokens, &mut usage);
        if let Some(rid) = response_id {
            encode_bytes_field(7, rid.as_bytes(), &mut usage);
        }
        encode_varint_field(9, reasoning_tokens, &mut usage);
        encode_varint_field(10, response_output_tokens, &mut usage);
        usage
    }

    fn encode_step_metadata(
        created_secs: i64,
        completed_secs: Option<i64>,
        primary_usage: &[u8],
        step_model_name: Option<(u32, &str, u64)>,
        retries: &[Vec<u8>],
    ) -> Vec<u8> {
        let mut meta = Vec::new();
        encode_bytes_field(1, &encode_timestamp(created_secs, 0), &mut meta);
        if let Some(comp) = completed_secs {
            encode_bytes_field(8, &encode_timestamp(comp, 0), &mut meta);
        }
        encode_bytes_field(9, primary_usage, &mut meta);
        if let Some((name_field, name, model_id)) = step_model_name {
            let mut m = Vec::new();
            if model_id > 0 {
                encode_varint_field(1, model_id, &mut m);
            }
            encode_bytes_field(name_field, name.as_bytes(), &mut m);
            encode_bytes_field(24, &m, &mut meta);
        }
        for retry_usage in retries {
            let mut retry_msg = Vec::new();
            encode_bytes_field(2, retry_usage, &mut retry_msg);
            encode_bytes_field(28, &retry_msg, &mut meta);
        }
        meta
    }

    fn encode_gen_metadata_row(
        name_field: u32,
        model_display_name: &str,
        model_id: u64,
        usage: Option<&[u8]>,
        ts_secs: Option<i64>,
    ) -> Vec<u8> {
        let mut inner = Vec::new();
        if model_id > 0 {
            encode_varint_field(3, model_id, &mut inner);
        }
        if let Some(u) = usage {
            encode_bytes_field(4, u, &mut inner);
        }
        if let Some(ts) = ts_secs {
            let mut f9 = Vec::new();
            encode_bytes_field(4, &encode_timestamp(ts, 0), &mut f9);
            encode_bytes_field(9, &f9, &mut inner);
        }
        encode_bytes_field(name_field, model_display_name.as_bytes(), &mut inner);
        let mut outer = Vec::new();
        encode_bytes_field(1, &inner, &mut outer);
        outer
    }

    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");

    let primary_dir = home
        .join(".gemini")
        .join("antigravity")
        .join("conversations");
    let cli_dir = home
        .join(".gemini")
        .join("antigravity-cli")
        .join("conversations");
    let instance_dir = data
        .join("providers")
        .join("antigravity")
        .join("profile-a")
        .join("conversations");
    fs::create_dir_all(&primary_dir).unwrap();
    fs::create_dir_all(&cli_dir).unwrap();
    fs::create_dir_all(&instance_dir).unwrap();

    let now = parse_utc("2026-11-30T12:00:00Z");
    let ten_days_ago = parse_utc("2026-11-20T10:00:00Z").timestamp();
    let today_completed = parse_utc("2026-11-30T11:00:00Z").timestamp();

    // 1. Primary WAL-mode DB using REAL Antigravity schema: separate `gen_metadata(idx, data)`
    // and `steps(idx, metadata)` tables, kept open with wal_autocheckpoint=0 so rows live in `-wal`.
    let live_db_path = primary_dir.join("conv-live.db");
    let live_conn = Connection::open(&live_db_path).expect("open live WAL db");
    live_conn
        .execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA wal_autocheckpoint=0;
             CREATE TABLE gen_metadata (idx INTEGER, data BLOB);
             CREATE TABLE steps (idx INTEGER, metadata BLOB);",
        )
        .unwrap();

    // Row 0: field 3 = 1000 == field 9 (300 thinking) + field 10 (700 visible response).
    // Model name comes from joined `gen_metadata(idx=0)` (field 1 -> 21 = "Gemini 4 Neon").
    // Plus a retry usage (step field 28 -> 2) with visible-only f3=500, f9=100, f10=500 and
    // model_enum=1402 (resolved via MODEL_IDS -> "claude-opus-5-5")!
    let usage_1 = encode_usage_stats(1532, 1_000, 1_000, 200, 500, Some("resp-001"), 300, 700);
    let retry_usage = encode_usage_stats(1402, 400, 500, 0, 100, Some("resp-retry-001"), 100, 500);
    let meta_1 = encode_step_metadata(
        ten_days_ago,
        Some(today_completed),
        &usage_1,
        None,
        &[retry_usage],
    );
    let gen_1 = encode_gen_metadata_row(21, "Gemini 4 Neon", 1532, None, None);
    live_conn
        .execute(
            "INSERT INTO gen_metadata (idx, data) VALUES (0, ?1)",
            (&gen_1,),
        )
        .unwrap();
    live_conn
        .execute(
            "INSERT INTO steps (idx, metadata) VALUES (0, ?1)",
            (&meta_1,),
        )
        .unwrap();

    // Row 1: zero tokens with no response_id -> MUST be skipped!
    let usage_zero = encode_usage_stats(1532, 0, 0, 0, 0, None, 0, 0);
    let meta_zero = encode_step_metadata(today_completed, None, &usage_zero, None, &[]);
    live_conn
        .execute(
            "INSERT INTO steps (idx, metadata) VALUES (1, ?1)",
            (&meta_zero,),
        )
        .unwrap();

    // Row 2: truncated/corrupt protobuf blob -> MUST fail safely without panicking!
    let corrupt_blob: &[u8] = &[
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    ];
    live_conn
        .execute(
            "INSERT INTO steps (idx, metadata) VALUES (2, ?1)",
            (corrupt_blob,),
        )
        .unwrap();

    // Verify `-wal` actually exists and is non-empty (live uncheckpointed WAL frames).
    let wal_path = primary_dir.join("conv-live.db-wal");
    assert!(wal_path.exists() && fs::metadata(&wal_path).unwrap().len() > 0);

    // 2. Duplicate DB under `<data_dir>/providers/antigravity/profile-a/conversations/`
    // containing the exact same `field 7` ("resp-001") -> MUST deduplicate to 1 event!
    {
        let dup_conn = Connection::open(instance_dir.join("conv-dup.db")).unwrap();
        dup_conn
            .execute_batch(
                "CREATE TABLE gen_metadata (idx INTEGER, data BLOB);
                 CREATE TABLE steps (idx INTEGER, metadata BLOB);",
            )
            .unwrap();
        let meta_dup = encode_step_metadata(
            ten_days_ago,
            Some(today_completed),
            &usage_1,
            Some((12, "Gemini 4 Neon", 1532)),
            &[],
        );
        dup_conn
            .execute(
                "INSERT INTO steps (idx, metadata) VALUES (0, ?1)",
                (&meta_dup,),
            )
            .unwrap();
    }

    // 3. `gen_metadata`-only DB (NO `steps` table!) under `antigravity-cli/conversations/`
    // with `trajectory_metadata_blob` timestamp fallback and field 19 = "Orchestrator".
    {
        let cli_conn = Connection::open(cli_dir.join("conv-cli.db")).unwrap();
        cli_conn
            .execute_batch(
                "CREATE TABLE gen_metadata (idx INTEGER, data BLOB);
                 CREATE TABLE trajectory_metadata_blob (data BLOB);",
            )
            .unwrap();
        let mut traj = Vec::new();
        encode_bytes_field(2, &encode_timestamp(today_completed, 0), &mut traj);
        cli_conn
            .execute(
                "INSERT INTO trajectory_metadata_blob (data) VALUES (?1)",
                (&traj,),
            )
            .unwrap();
        let usage_2 = encode_usage_stats(1667, 500, 400, 0, 100, Some("resp-002"), 150, 250);
        let gen_2 = encode_gen_metadata_row(19, "Orchestrator", 1667, Some(&usage_2), None);
        cli_conn
            .execute(
                "INSERT INTO gen_metadata (idx, data) VALUES (0, ?1)",
                (&gen_2,),
            )
            .unwrap();
    }

    // 4a. Summary index DB (`conversation_summaries.db`) is skipped before stat/open.
    {
        let idx_conn = Connection::open(primary_dir.join("conversation_summaries.db")).unwrap();
        idx_conn
            .execute_batch("CREATE TABLE summaries (id INTEGER PRIMARY KEY, title TEXT);")
            .unwrap();
    }

    // 4b. Other non-conversation DB inside `conversations/` (neither `gen_metadata` nor `steps`) -> ignored cleanly.
    {
        let other_conn = Connection::open(primary_dir.join("misc_index.db")).unwrap();
        other_conn
            .execute_batch("CREATE TABLE summaries (id INTEGER PRIMARY KEY, title TEXT);")
            .unwrap();
    }

    let mut ledger = UsageLedger::open(UsageLedgerConfig::new(&home, Some(data)));
    let stats = ledger.scan().expect("initial WAL scan");
    assert_eq!(stats.files_discovered, 4);
    assert_eq!(stats.files_scanned, 4);

    // Must be classified strictly under Antigravity (never Gemini).
    let snap = ledger.snapshot_at(now);
    assert!(
        snap.all
            .by_provider
            .iter()
            .all(|r| r.provider == UsageProvider::Antigravity)
    );
    // 3 distinct events: resp-001 (deduped across 2 DBs), resp-retry-001 (retry), resp-002 (gen-only).
    assert_eq!(snap.today.totals.event_count, 3);
    assert_eq!(snap.all.totals.event_count, 3);

    // Check resp-001 ("gemini-4-neon") token non-overlap and exact cost (ZERO thinking double-count!):
    // input=1000, cache_read=500, cache_write=200, output=700, reasoning=300 => total=2700 (NOT 3000!).
    let neon = snap
        .today
        .by_model
        .iter()
        .find(|m| m.model == "gemini-4-neon")
        .expect("gemini-4-neon row");
    assert_eq!(neon.aggregate.event_count, 1);
    assert_eq!(neon.aggregate.input_tokens, 1_000);
    assert_eq!(neon.aggregate.cache_read_tokens, 500);
    assert_eq!(neon.aggregate.cache_write_tokens, 200);
    assert_eq!(neon.aggregate.output_tokens, 700);
    assert_eq!(neon.aggregate.reasoning_tokens, 300);
    assert_eq!(
        neon.aggregate.output_tokens + neon.aggregate.reasoning_tokens,
        1_000
    );
    assert_eq!(neon.aggregate.total_tokens, 2_700);
    // gemini-4-neon: in=$2.00, cr=$0.20, cw=$2.00, out=$12.00, reasoning=$12.00 per 1M:
    // (1000*2 + 500*0.2 + 200*2 + 700*12 + 300*12) / 1e6 = 14500 / 1e6 = 0.0145 USD.
    assert_approx(neon.aggregate.effective_cost_usd, 0.0145);

    // Check retry event resolved via MODEL_IDS (1402 -> "claude-opus-5-5") AND visible-only f3=500,
    // f9=100, f10=500 => total_output=max(500, 600)=600, reasoning=100, output=500 (zero undercount!).
    let retry = snap
        .today
        .by_model
        .iter()
        .find(|m| m.model == "claude-opus-5-5")
        .expect("claude-opus-5-5 retry row");
    assert_eq!(retry.aggregate.output_tokens, 500);
    assert_eq!(retry.aggregate.reasoning_tokens, 100);
    assert_eq!(retry.aggregate.total_tokens, 1_100);
    assert!(retry.aggregate.effective_cost_usd > 0.0);

    // Check resp-002 from `gen_metadata`-only DB ("Orchestrator" + model_id 1667 -> "gemini-pro-orchestrator").
    let orch = snap
        .today
        .by_model
        .iter()
        .find(|m| m.model == "gemini-pro-orchestrator")
        .expect("gemini-pro-orchestrator row from gen_metadata-only DB");
    assert_eq!(orch.aggregate.output_tokens, 250);
    assert_eq!(orch.aggregate.reasoning_tokens, 150);
    assert_eq!(orch.aggregate.total_tokens, 1_000);
    // (500*2 + 100*0.2 + 250*12 + 150*12) / 1e6 = 5820 / 1e6 = 0.00582 USD.
    assert_approx(orch.aggregate.effective_cost_usd, 0.00582);

    // Second scan with no WAL changes skips all 4 DBs.
    let stats_noop = ledger.scan().expect("noop WAL scan");
    assert_eq!(stats_noop.files_skipped_unchanged, 4);
    assert_eq!(stats_noop.files_scanned, 0);

    // Commit a NEW row into the live `-wal` WITHOUT checkpointing the main `.db` file!
    let usage_3 = encode_usage_stats(1532, 200, 100, 0, 0, Some("resp-003"), 40, 60);
    let meta_3 = encode_step_metadata(
        today_completed,
        Some(today_completed + 60),
        &usage_3,
        Some((8, "Gemini 4 Neon", 1532)),
        &[],
    );
    live_conn
        .execute(
            "INSERT INTO steps (idx, metadata) VALUES (3, ?1)",
            (&meta_3,),
        )
        .unwrap();

    // WAL stamp change MUST trigger rescan and pick up resp-003 immediately!
    let stats_wal_update = ledger.scan().expect("live WAL update scan");
    assert_eq!(stats_wal_update.files_scanned, 1);
    assert_eq!(stats_wal_update.events_added, 1);

    let snap2 = ledger.snapshot_at(now);
    assert_eq!(snap2.today.totals.event_count, 4);
    drop(live_conn);
}

#[test]
fn scans_cursor_acp_store_db_grok_jsonl_and_display_name_pricing_aliases() {
    use rusqlite::Connection;

    // 1. Verify display-name normalization and aliases resolve cleanly in both pinned table and catalog.
    let catalog = PricingCatalog::default_offline();
    for (display, canonical) in [
        ("Gemini 4 Neon", "gemini-4-neon"),
        ("Gemini 4 Carbon", "gemini-4-carbon"),
        ("Gemini 4 Hydrogen", "gemini-4-hydrogen"),
        ("Orchestrator", "gemini-pro-orchestrator"),
        (
            "Gemini Pro Orchestrator Neon",
            "gemini-pro-orchestrator-neon",
        ),
        (
            "Gemini Pro Orchestrator Argon",
            "gemini-pro-orchestrator-argon",
        ),
    ] {
        assert_eq!(
            lookup_pricing(display).map(|p| p.canonical_model),
            Some(canonical),
            "pinned lookup failed for display name `{display}`"
        );
        assert_eq!(
            catalog.lookup(display).map(|p| p.canonical_model),
            Some(canonical.to_owned()),
            "catalog lookup failed for display name `{display}`"
        );
    }

    // 2. Cursor acp-sessions/*/store.db + Grok ~/.grok/**/*.jsonl end-to-end scan.
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");

    let cursor_acp_dir = home
        .join(".cursor")
        .join("acp-sessions")
        .join("cursor-acp-42");
    fs::create_dir_all(&cursor_acp_dir).unwrap();
    {
        let conn = Connection::open(cursor_acp_dir.join("store.db")).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE blobs (id TEXT PRIMARY KEY, created_at TEXT, data TEXT);
             CREATE TABLE turns (id TEXT PRIMARY KEY, model TEXT, timestamp TEXT, input_tokens INTEGER, cache_read_tokens INTEGER, output_tokens INTEGER, reasoning_tokens INTEGER, cost_usd REAL);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO blobs (id, created_at, data) VALUES (?1, ?2, ?3)",
            (
                "blob-1",
                "2026-11-30T10:00:00Z",
                r#"{"model":"claude-sonnet-4-6","usage":{"inputTokens":400,"cacheReadTokens":100,"outputTokens":80}}"#,
            ),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO turns (id, model, timestamp, input_tokens, cache_read_tokens, output_tokens, reasoning_tokens, cost_usd) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            (
                "turn-1",
                "gpt-5.4",
                "2026-11-30T10:05:00Z",
                300i64,
                50i64,
                90i64,
                10i64,
                0.005f64,
            ),
        )
        .unwrap();
    }

    let grok_dir = home.join(".grok").join("sessions");
    fs::create_dir_all(&grok_dir).unwrap();
    fs::write(
        grok_dir.join("grok-1.jsonl"),
        concat!(
            r#"{"id":"gk-1","sessionId":"grok-sess-1","model":"grok-4","timestamp":"2026-11-30T10:10:00Z","usage":{"prompt_tokens":1000,"prompt_tokens_details":{"cached_tokens":300},"completion_tokens":200,"completion_tokens_details":{"reasoning_tokens":50},"total_tokens":1200}}"#,
            "\n"
        ),
    )
    .unwrap();

    let mut ledger = UsageLedger::in_memory(UsageLedgerConfig::new(&home, None));
    let stats = ledger.scan_without_save();
    assert_eq!(stats.files_discovered, 2);
    assert_eq!(stats.files_scanned, 2);

    let snap = ledger.snapshot_at(parse_utc("2026-11-30T12:00:00Z"));

    let cur = snap
        .today
        .by_provider
        .iter()
        .find(|r| r.provider == UsageProvider::Cursor)
        .expect("cursor row");
    assert_eq!(cur.aggregate.event_count, 2);
    assert_eq!(cur.aggregate.input_tokens, 700);
    assert_eq!(cur.aggregate.cache_read_tokens, 150);
    assert_eq!(cur.aggregate.output_tokens, 170);
    assert_eq!(cur.aggregate.reasoning_tokens, 10);
    assert_approx(cur.aggregate.reported_cost_usd.unwrap(), 0.005);

    let grok = snap
        .today
        .by_provider
        .iter()
        .find(|r| r.provider == UsageProvider::Grok)
        .expect("grok row");
    assert_eq!(grok.aggregate.event_count, 1);
    assert_eq!(grok.aggregate.input_tokens, 700);
    assert_eq!(grok.aggregate.cache_read_tokens, 300);
    assert_eq!(grok.aggregate.output_tokens, 150);
    assert_eq!(grok.aggregate.reasoning_tokens, 50);
    assert_eq!(grok.aggregate.total_tokens, 1_200);
    assert_eq!(grok.aggregate.priced_event_count, 1);
}

#[test]
fn rotated_and_removed_files_preserve_totals_and_avoid_double_counting_on_rename_or_reappear() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    let sessions_dir = home.join(".codex").join("sessions").join("2026").join("12");
    fs::create_dir_all(&sessions_dir).unwrap();

    let file_a = sessions_dir.join("sess-a.jsonl");
    let line_1 = concat!(
        r#"{"timestamp":"2026-12-01T10:00:00Z","type":"session_meta","payload":{"id":"codex-rot-1","model":"gpt-5.4"}}"#,
        "\n",
        r#"{"timestamp":"2026-12-01T10:01:00Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":400,"cached_input_tokens":0,"output_tokens":100,"reasoning_output_tokens":0,"total_tokens":500}}}}"#,
        "\n"
    );
    fs::write(&file_a, line_1).unwrap();

    let config = UsageLedgerConfig::new(&home, Some(data));
    let mut ledger = UsageLedger::open(config.clone());
    ledger.scan().unwrap();
    let now = parse_utc("2026-12-01T12:00:00Z");
    assert_eq!(ledger.snapshot_at(now).today.totals.event_count, 1);
    assert_eq!(ledger.snapshot_at(now).today.totals.total_tokens, 500);

    // 1. Rename within discovered directory + append a new event: must migrate cursor without
    //    double-counting the first event!
    let file_b = sessions_dir.join("sess-b.jsonl");
    fs::rename(&file_a, &file_b).unwrap();
    {
        let mut f = OpenOptions::new().append(true).open(&file_b).unwrap();
        f.write_all(
            concat!(
                r#"{"timestamp":"2026-12-01T10:02:00Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":200,"cached_input_tokens":0,"output_tokens":50,"reasoning_output_tokens":0,"total_tokens":250}}}}"#,
                "\n"
            )
            .as_bytes(),
        )
        .unwrap();
    }
    let s_rename = ledger.scan().unwrap();
    assert_eq!(s_rename.files_pruned, 0);
    assert_eq!(s_rename.events_added, 1);
    let snap_rename = ledger.snapshot_at(now);
    assert_eq!(snap_rename.today.totals.event_count, 2);
    assert_eq!(snap_rename.today.totals.total_tokens, 750);

    // 2. Rotate away outside discovered `.jsonl` files (e.g. `sess-b.jsonl.1`):
    //    active cursor is pruned, historical totals MUST be preserved across rescans AND restart!
    let rotated_away = sessions_dir.join("sess-b.jsonl.1");
    fs::rename(&file_b, &rotated_away).unwrap();
    let s_rot = ledger.scan().unwrap();
    assert_eq!(s_rot.files_pruned, 1);
    assert!(ledger.cursor_store().files.is_empty());
    assert_eq!(ledger.cursor_store().archived_files.len(), 1);
    assert_eq!(ledger.snapshot_at(now).today.totals.event_count, 2);
    assert_eq!(ledger.snapshot_at(now).today.totals.total_tokens, 750);

    // Reopen from disk to prove archived totals survive host restart.
    let mut reopened = UsageLedger::open(config.clone());
    reopened.scan().unwrap();
    assert_eq!(reopened.snapshot_at(now).today.totals.event_count, 2);
    assert_eq!(reopened.snapshot_at(now).today.totals.total_tokens, 750);

    // 3. Re-expose the rotated file back as a `.jsonl` file: must restore archived cursor
    //    without double-counting any historical events!
    let restored_path = sessions_dir.join("sess-restored.jsonl");
    fs::rename(&rotated_away, &restored_path).unwrap();
    let s_reappear = reopened.scan().unwrap();
    assert_eq!(s_reappear.events_added, 0);
    assert!(reopened.cursor_store().archived_files.is_empty());
    assert_eq!(reopened.cursor_store().files.len(), 1);
    assert_eq!(reopened.snapshot_at(now).today.totals.event_count, 2);
    assert_eq!(reopened.snapshot_at(now).today.totals.total_tokens, 750);

    // 4. Permanently delete the file: totals remain preserved forever in historical archive.
    fs::remove_file(&restored_path).unwrap();
    let s_del = reopened.scan().unwrap();
    assert_eq!(s_del.files_pruned, 1);
    assert_eq!(reopened.snapshot_at(now).all.totals.event_count, 2);
    assert_eq!(reopened.snapshot_at(now).all.totals.total_tokens, 750);
}

#[tokio::test]
async fn service_background_pricing_refresh_and_json_overrides_and_bounded_cold_query() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    struct CountingFetcher {
        calls: AtomicUsize,
        result: Result<String, String>,
    }

    impl PricingFetcher for CountingFetcher {
        fn fetch(&self, _url: &str) -> Result<String, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.result.clone()
        }
    }

    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    let sessions_dir = home.join(".codex").join("sessions").join("2026").join("12");
    fs::create_dir_all(&sessions_dir).unwrap();
    let now_ts = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    fs::write(
        sessions_dir.join("custom-model.jsonl"),
        format!(
            "{{\"type\":\"turn_context\",\"timestamp\":\"{now_ts}\",\"payload\":{{\"model\":\"my-remote-only-model\"}}}}\n\
             {{\"type\":\"event_msg\",\"timestamp\":\"{now_ts}\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"input_tokens\":1000000,\"cached_input_tokens\":0,\"output_tokens\":0,\"reasoning_output_tokens\":0,\"total_tokens\":1000000}}}}}}}}\n"
        ),
    )
    .unwrap();

    // 1. Offline fetcher fails gracefully without breaking startup or scans.
    let offline_fetcher = Arc::new(CountingFetcher {
        calls: AtomicUsize::new(0),
        result: Err("offline network".to_owned()),
    });
    let cfg = UsageLedgerConfig::new(&home, Some(data.clone()));
    let offline_svc = UsageLedgerService::with_refresh_interval_and_fetcher(
        cfg.clone(),
        Duration::from_secs(60),
        offline_fetcher.clone(),
    );
    let offline_err = offline_svc.refresh_pricing_if_stale().await;
    assert!(offline_err.is_err());
    assert_eq!(offline_fetcher.calls.load(Ordering::SeqCst), 1);
    offline_svc.start_background();
    let offline_snap = offline_svc.query(true).await;
    assert_eq!(offline_snap.all.totals.event_count, 1);
    assert_eq!(offline_snap.all.totals.unpriced_event_count, 1);
    offline_svc.shutdown();

    // 2. Working remote pricing fetcher populates cache in background and prices the model.
    let remote_json = r#"{
        "my-remote-only-model": {
            "input_cost_per_token": 0.000004,
            "output_cost_per_token": 0.000012
        }
    }"#;
    let online_fetcher = Arc::new(CountingFetcher {
        calls: AtomicUsize::new(0),
        result: Ok(remote_json.to_owned()),
    });
    let svc = UsageLedgerService::with_refresh_interval_and_fetcher(
        cfg,
        Duration::from_secs(60),
        online_fetcher.clone(),
    );

    // Cold `snapshot_or_trigger_refresh` returns immediately (cached empty) and warms in background!
    let cold = svc.snapshot_or_trigger_refresh();
    assert_eq!(cold.all.totals.event_count, 0);

    let mut rx = svc.subscribe();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let snap = rx.borrow_and_update().clone();
            if snap.all.totals.event_count == 1
                && snap.all.totals.priced_event_count == 1
                && (snap.all.totals.estimated_cost_usd - 4.0).abs() < 1e-6
            {
                break;
            }
            rx.changed().await.unwrap();
        }
    })
    .await
    .expect("background scan + background pricing refresh priced remote-only model");
    assert!(data.join("usage-pricing-cache.json").exists());
    assert!(!svc.pricing_status().cache_stale);

    // 3. Settings JSON overrides take precedence over remote catalog and immediately update snapshot.
    svc.apply_pricing_overrides_json(&serde_json::json!({
        "my-remote-only-model": {
            "inputPerMillion": 9.5,
            "outputPerMillion": 20.0
        }
    }))
    .unwrap();
    let overridden = svc.snapshot();
    assert_approx(overridden.all.totals.estimated_cost_usd, 9.5);

    // 4. `query_bounded(true, ...)` returns fresh snapshot promptly when scan is fast.
    let bounded = svc.query_bounded(true, Duration::from_secs(4)).await;
    assert_approx(bounded.all.totals.estimated_cost_usd, 9.5);

    svc.shutdown();
}

#[test]
fn archived_cursor_survives_inode_reuse_and_compacts_bounded_archive_totals() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    let sessions_dir = home.join(".codex").join("sessions").join("2026").join("12");
    fs::create_dir_all(&sessions_dir).unwrap();

    // Create 260 distinct rotated files (> MAX_ARCHIVED_FILE_CURSORS = 256) and delete them all;
    // historical totals must survive 100% while `archived_files` stays compacted & bounded.
    let cfg = UsageLedgerConfig::new(&home, Some(data.clone()));
    let mut ledger = UsageLedger::open(cfg.clone());
    let now_ts = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let mut created_paths = Vec::new();
    for i in 0..260u64 {
        let p = sessions_dir.join(format!("sess-{i:04}.jsonl"));
        let line = format!(
            "{{\"type\":\"session_meta\",\"timestamp\":\"{now_ts}\",\"payload\":{{\"id\":\"sess-{i:04}\"}}}}\n\
             {{\"type\":\"turn_context\",\"timestamp\":\"{now_ts}\",\"payload\":{{\"model\":\"gpt-5.4\"}}}}\n\
             {{\"type\":\"event_msg\",\"timestamp\":\"{now_ts}\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"input_tokens\":10,\"cached_input_tokens\":0,\"output_tokens\":5,\"reasoning_output_tokens\":0,\"total_tokens\":15}}}}}}}}\n"
        );
        fs::write(&p, line).unwrap();
        created_paths.push(p);
    }
    ledger.scan().unwrap();
    assert_eq!(ledger.snapshot_local().all.totals.total_tokens, 260 * 15);

    // Delete all 260 files and scan again -> all archived, compacted <= 257 entries, totals preserved!
    for p in &created_paths {
        fs::remove_file(p).unwrap();
    }
    ledger.scan().unwrap();
    let after_delete = ledger.snapshot_local();
    assert_eq!(after_delete.all.totals.total_tokens, 260 * 15);
    assert!(
        ledger.cursor_store_archived_len() <= 257,
        "archived_files must stay bounded via rollup compaction, got {}",
        ledger.cursor_store_archived_len()
    );

    // Now write a brand-new unrelated file (which on ext4 commonly reuses one of the freed inodes);
    // verify its events ADD to the preserved historical total instead of wiping any archived events.
    let new_file = sessions_dir.join("brand-new-after-delete.jsonl");
    fs::write(
        &new_file,
        format!(
            "{{\"type\":\"turn_context\",\"timestamp\":\"{now_ts}\",\"payload\":{{\"model\":\"gpt-5.4\"}}}}\n\
             {{\"type\":\"event_msg\",\"timestamp\":\"{now_ts}\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"input_tokens\":100,\"cached_input_tokens\":0,\"output_tokens\":20,\"reasoning_output_tokens\":0,\"total_tokens\":120}}}}}}}}\n"
        ),
    )
    .unwrap();
    ledger.scan().unwrap();
    assert_eq!(
        ledger.snapshot_local().all.totals.total_tokens,
        260 * 15 + 120
    );
}

#[test]
fn scans_pi_and_omo_session_history_like_goat1_and_counts_a_forked_copy_once() {
    // v1 packages/provider-pi/src/server/usage.ts:28-120 @ 916b5ccc1b2 (goat2_ts_p6_usage_reconcile U8).
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let pi_dir = home.join(".pi").join("agent").join("sessions");
    let first = pi_dir
        .join("--home-dev-repo--")
        .join("2026-11-30T10-00-00_a.jsonl");
    let fork = pi_dir
        .join("--home-dev-repo--")
        .join("2026-11-30T11-00-00_b.jsonl");
    fs::create_dir_all(first.parent().unwrap()).unwrap();
    let m1 = r#"{"type":"message","id":"m1","parentId":null,"timestamp":"2026-11-30T10:01:00.000Z","message":{"role":"assistant","provider":"anthropic","model":"claude-sonnet-4-5","usage":{"input":1000,"output":300,"cacheRead":5000,"cacheWrite":200,"reasoning":100,"cost":{"total":0.05}}}}"#;
    let first_lines = [
        r#"{"type":"session","id":"pi-sess-1","timestamp":"2026-11-30T10:00:00.000Z","cwd":"/home/dev/repo"}"#,
        m1,
        r#"{"type":"message","id":"u1","timestamp":"2026-11-30T10:00:30.000Z","message":{"role":"user","content":"hi"}}"#,
        r#"{"type":"message","id":"t1","timestamp":"2026-11-30T10:02:00.000Z","message":{"role":"toolResult","usage":{"input":50,"output":10,"cost":{"total":0.001}}}}"#,
        r#"{"type":"compaction","id":"c1","timestamp":"2026-11-30T10:03:00.000Z","usage":{"input":2000,"output":400}}"#,
        r#"{"type":"message","id":"m2","timestamp":"2026-11-30T10:04:00.000Z","message":{"role":"assistant","provider":"anthropic","model":"claude-sonnet-4-5","responseModel":"claude-sonnet-4-5-20250929","usage":{"input":10,"output":5}}}"#,
        r#"{"type":"message","id":"m0","timestamp":"2026-11-30T10:05:00.000Z","message":{"role":"assistant","provider":"anthropic","model":"claude-sonnet-4-5","usage":{"input":0,"output":0}}}"#,
    ];
    fs::write(&first, first_lines.join("\n") + "\n").unwrap();
    // A fork keeps the parent's record ids and timestamps: the copied m1 must count once.
    let fork_lines = [
        r#"{"type":"session","id":"pi-sess-2","timestamp":"2026-11-30T11:00:00.000Z","cwd":"/home/dev/repo"}"#,
        m1,
        r#"{"type":"message","id":"m9","timestamp":"2026-11-30T11:01:00.000Z","message":{"role":"assistant","provider":"anthropic","model":"claude-sonnet-4-5","usage":{"input":7,"output":3}}}"#,
    ];
    fs::write(&fork, fork_lines.join("\n") + "\n").unwrap();
    let omo = home
        .join(".omo")
        .join("agent")
        .join("sessions")
        .join("x")
        .join("omo-1.jsonl");
    fs::create_dir_all(omo.parent().unwrap()).unwrap();
    fs::write(
        &omo,
        concat!(
            r#"{"type":"session","id":"omo-sess-1","timestamp":"2026-11-30T09:00:00.000Z"}"#,
            "\n",
            r#"{"type":"usage","id":"o1","timestamp":"2026-11-30T09:01:00.000Z","provider":"openai","model":"gpt-6.1-terra","usage":{"input":40,"output":20,"cost":{"total":0.002}}}"#,
            "\n"
        ),
    )
    .unwrap();

    let mut ledger = UsageLedger::in_memory(UsageLedgerConfig::new(&home, None));
    let stats = ledger.scan_without_save();
    assert_eq!(stats.files_discovered, 3);
    let snap = ledger.snapshot_at(parse_utc("2026-11-30T12:00:00Z"));

    let pi = snap
        .today
        .by_provider
        .iter()
        .find(|r| r.provider == UsageProvider::Pi)
        .expect("pi row");
    assert_eq!(pi.aggregate.event_count, 5);
    assert_eq!(pi.aggregate.input_tokens, 1000 + 50 + 2000 + 10 + 7);
    assert_eq!(pi.aggregate.cache_read_tokens, 5000);
    assert_eq!(pi.aggregate.cache_write_tokens, 200);
    assert_eq!(pi.aggregate.output_tokens, 200 + 10 + 400 + 5 + 3);
    assert_eq!(pi.aggregate.reasoning_tokens, 100);

    let mut models: Vec<&str> = snap
        .today
        .by_model
        .iter()
        .filter(|r| r.provider == UsageProvider::Pi)
        .map(|r| r.model.as_str())
        .collect();
    models.sort_unstable();
    assert_eq!(
        models,
        [
            "Tools/summaries",
            "anthropic/claude-sonnet-4-5",
            "anthropic/claude-sonnet-4-5-20250929"
        ]
    );
    let mut sessions: Vec<&str> = snap
        .today
        .by_session
        .iter()
        .filter(|r| r.provider == UsageProvider::Pi)
        .map(|r| r.session_id.as_str())
        .collect();
    sessions.sort_unstable();
    assert_eq!(sessions, ["pi-sess-1", "pi-sess-2"]);

    let omo_row = snap
        .today
        .by_provider
        .iter()
        .find(|r| r.provider == UsageProvider::Omo)
        .expect("omo row");
    assert_eq!(omo_row.aggregate.event_count, 1);
    assert_eq!(omo_row.aggregate.input_tokens, 40);
    assert_approx(omo_row.aggregate.reported_cost_usd.unwrap(), 0.002);

    let wire = to_wire_snapshot(&snap);
    assert!(
        wire.today
            .by_provider
            .iter()
            .any(|r| r.provider.as_str() == "pi")
    );
    assert!(
        wire.today
            .by_provider
            .iter()
            .any(|r| r.provider.as_str() == "omo")
    );
}

#[test]
fn pi_and_omo_session_dirs_follow_their_environment_variables() {
    // v1 resolvePiSessionsDir (packages/provider-pi/src/server/usage.ts:224-236) and resolveOmoSessionsDir /
    // resolveOmoAgentDir (profile.ts:46-71) @ 916b5ccc1b2.
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |key: &str| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_owned())
        }
    };
    let none = UsageLedgerConfig::new(&home, None).with_env(env(&[]));
    assert_eq!(none.effective_pi_dir(), home.join(".pi/agent/sessions"));
    assert_eq!(none.effective_omo_dir(), home.join(".omo/agent/sessions"));

    let session = UsageLedgerConfig::new(&home, None).with_env(env(&[
        ("PI_CODING_AGENT_SESSION_DIR", "~/pi-sessions"),
        ("PI_CODING_AGENT_DIR", "/opt/pi-agent"),
    ]));
    assert_eq!(session.effective_pi_dir(), home.join("pi-sessions"));
    // OMO falls back to PI_CODING_AGENT_DIR for its agent dir.
    assert_eq!(
        session.effective_omo_dir(),
        PathBuf::from("/opt/pi-agent/sessions")
    );

    let agent = UsageLedgerConfig::new(&home, None).with_env(env(&[
        ("PI_CODING_AGENT_DIR", "/opt/pi-agent"),
        ("OMO_CODING_AGENT_SESSION_DIR", "/srv/omo"),
    ]));
    assert_eq!(
        agent.effective_pi_dir(),
        PathBuf::from("/opt/pi-agent/sessions")
    );
    assert_eq!(agent.effective_omo_dir(), PathBuf::from("/srv/omo"));

    // OMO's own session variable, then the engine's, then the agent folder.
    let engine = UsageLedgerConfig::new(&home, None).with_env(env(&[
        ("OMO_CODING_AGENT_DIR", "/opt/omo-agent"),
        ("SENPI_CODING_AGENT_SESSION_DIR", "~/engine-sessions"),
    ]));
    assert_eq!(engine.effective_omo_dir(), home.join("engine-sessions"));
    let both = UsageLedgerConfig::new(&home, None).with_env(env(&[
        ("SENPI_CODING_AGENT_SESSION_DIR", "~/engine-sessions"),
        ("OMO_CODING_AGENT_SESSION_DIR", "/srv/omo"),
    ]));
    assert_eq!(both.effective_omo_dir(), PathBuf::from("/srv/omo"));

    // A relative path depends on the agent's working directory: ignored.
    let relative = UsageLedgerConfig::new(&home, None)
        .with_env(env(&[("PI_CODING_AGENT_SESSION_DIR", "rel/sessions")]));
    assert_eq!(relative.effective_pi_dir(), home.join(".pi/agent/sessions"));

    // OMO's settings.json sessionDir applies when its session variable is unset.
    let omo_agent = home.join(".omo").join("agent");
    fs::create_dir_all(&omo_agent).unwrap();
    fs::write(
        omo_agent.join("settings.json"),
        r#"{"sessionDir":"~/omo-elsewhere"}"#,
    )
    .unwrap();
    let settings = UsageLedgerConfig::new(&home, None).with_env(env(&[]));
    assert_eq!(settings.effective_omo_dir(), home.join("omo-elsewhere"));
}

/// Older OMO versions kept sessions in ~/.omo/sessions. They count beside the current folder, and once when both
/// names lead to the same files.
#[test]
fn omo_sessions_in_the_older_flat_folder_count_once() {
    let line = |id: &str| {
        format!(
            r#"{{"type":"usage","id":"{id}","timestamp":"2026-11-30T09:01:00.000Z","provider":"openai","model":"gpt-6.1-terra","usage":{{"input":40,"output":20}}}}"#
        ) + "
"
    };
    let events = |home: &Path, vars: &'static [(&'static str, &'static str)]| {
        let config = UsageLedgerConfig::new(home, None).with_env(|key| {
            let found = vars.iter().find(|(name, _)| *name == key);
            found.map(|(_, value)| (*value).to_owned())
        });
        let mut ledger = UsageLedger::in_memory(config);
        let files = ledger.scan_without_save().files_discovered;
        let snap = ledger.snapshot_at(parse_utc("2026-11-30T12:00:00Z"));
        let mut rows = snap.today.by_provider.iter();
        let omo = rows.find(|row| row.provider == UsageProvider::Omo);
        (files, omo.map_or(0, |row| row.aggregate.event_count))
    };
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let current = home.join(".omo/agent/sessions");
    let flat = home.join(".omo/sessions");
    fs::create_dir_all(&current).unwrap();
    fs::write(current.join("new.jsonl"), line("new")).unwrap();
    assert_eq!(events(&home, &[]), (1, 1), "no older folder");

    fs::create_dir_all(&flat).unwrap();
    fs::write(flat.join("old.jsonl"), line("old")).unwrap();
    assert_eq!(events(&home, &[]), (2, 2));
    // The older folder, or the one above it, named as the current one.
    let named = &[("OMO_CODING_AGENT_SESSION_DIR", "~/.omo/sessions")];
    assert_eq!(events(&home, named), (1, 1));
    let above = &[("OMO_CODING_AGENT_SESSION_DIR", "~/.omo")];
    assert_eq!(events(&home, above), (2, 2));

    #[cfg(unix)]
    {
        fs::remove_dir_all(&flat).unwrap();
        std::os::unix::fs::symlink(&current, &flat).unwrap();
        assert_eq!(events(&home, &[]), (1, 1), "a link to the current folder");
    }
}

#[test]
fn codex_scans_archived_sessions_respects_codex_home_dedups_copies_and_parses_cache_write_and_token_usage_record()
 {
    let dir = TempDir::new().unwrap();
    let home = dir.path().join("home");
    let custom_codex = dir.path().join("custom-codex-home");
    let data_dir = dir.path().join("data");
    fs::create_dir_all(custom_codex.join("sessions/2026/12")).unwrap();
    fs::create_dir_all(custom_codex.join("archived_sessions")).unwrap();
    fs::create_dir_all(data_dir.join("providers/codex/profile-a/sessions")).unwrap();

    // Session 1: uses `token_usage_record` for model (`anthropic/claude-opus-5-5`) + `event_msg:token_count`
    // with `cache_write_input_tokens` (subset of `input_tokens`).
    let rollout_active = [
        r#"{"timestamp":"2026-12-10T16:34:58Z","ordinal":1,"type":"session_meta","payload":{"id":"sess-codex-cw"}}"#,
        r#"{"timestamp":"2026-12-10T16:35:00Z","ordinal":2,"type":"token_usage_record","payload":{"session_id":"sess-codex-cw","model":"anthropic/claude-opus-5-5","usage":{"input_tokens":100367,"cached_input_tokens":0,"cache_write_input_tokens":100363,"output_tokens":366,"reasoning_output_tokens":210,"total_tokens":100733}}}"#,
        r#"{"timestamp":"2026-12-10T16:35:00Z","ordinal":3,"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100367,"cached_input_tokens":0,"cache_write_input_tokens":100363,"output_tokens":366,"reasoning_output_tokens":210,"total_tokens":100733},"last_token_usage":{"input_tokens":100367,"cached_input_tokens":0,"cache_write_input_tokens":100363,"output_tokens":366,"reasoning_output_tokens":210,"total_tokens":100733}}}}"#,
        r#"{"timestamp":"2026-12-10T16:36:00Z","ordinal":4,"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":205225,"cached_input_tokens":100363,"cache_write_input_tokens":104856,"output_tokens":3590,"reasoning_output_tokens":909,"total_tokens":208815},"last_token_usage":{"input_tokens":104858,"cached_input_tokens":100363,"cache_write_input_tokens":4493,"output_tokens":3224,"reasoning_output_tokens":699,"total_tokens":108082}}}}"#,
    ]
    .join("\n")
        + "\n";
    let active_path = custom_codex.join("sessions/2026/12/rollout-active.jsonl");
    fs::write(&active_path, &rollout_active).unwrap();
    // Duplicate copy in `archived_sessions` (different inode) must NOT double-count!
    fs::write(
        custom_codex.join("archived_sessions/rollout-active.jsonl"),
        &rollout_active,
    )
    .unwrap();

    // Session 2: only exists in `archived_sessions` with `gpt-6.1-terra`.
    let rollout_archived = [
        r#"{"timestamp":"2026-12-09T10:00:00Z","ordinal":1,"type":"session_meta","payload":{"id":"sess-archived-only"}}"#,
        r#"{"timestamp":"2026-12-09T10:00:01Z","ordinal":2,"type":"turn_context","payload":{"model":"gpt-6.1-terra"}}"#,
        r#"{"timestamp":"2026-12-09T10:00:02Z","ordinal":3,"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":400,"cache_write_input_tokens":0,"output_tokens":200,"reasoning_output_tokens":50,"total_tokens":1200}}}}"#,
    ]
    .join("\n")
        + "\n";
    fs::write(
        custom_codex.join("archived_sessions/rollout-archived.jsonl"),
        &rollout_archived,
    )
    .unwrap();

    // Session 3: inside `<data_dir>/providers/codex/profile-a/sessions`.
    let rollout_profile = [
        r#"{"timestamp":"2026-12-09T11:00:00Z","ordinal":1,"type":"turn_context","payload":{"model":"gpt-6.1-terra"}}"#,
        r#"{"timestamp":"2026-12-09T11:00:02Z","ordinal":2,"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":500,"cached_input_tokens":100,"output_tokens":50,"reasoning_output_tokens":0,"total_tokens":550}}}}"#,
    ]
    .join("\n")
        + "\n";
    fs::write(
        data_dir.join("providers/codex/profile-a/sessions/rollout-profile.jsonl"),
        &rollout_profile,
    )
    .unwrap();

    let codex_home_str = custom_codex.to_string_lossy().into_owned();
    let cfg = UsageLedgerConfig::new(&home, Some(data_dir))
        .with_env(|key| (key == "CODEX_HOME").then(|| codex_home_str.clone()));
    let mut ledger = UsageLedger::open(cfg);
    ledger.scan().unwrap();

    let now = chrono::DateTime::parse_from_rfc3339("2026-12-10T18:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let snap = ledger.snapshot_at(now);
    // Session 1 (2 turns, NOT 4 from copy!) + Session 2 (1 turn) + Session 3 (1 turn) = 4 events.
    assert_eq!(snap.all.totals.event_count, 4);

    // Verify Session 1 (`anthropic/claude-opus-5-5`) non-overlapping split:
    // Turn 1: fresh=4, cache_read=0, cache_write=100363, output=156, reasoning=210 => total=100733
    // Turn 2 delta: input_delta=104858, cached_delta=100363, cw_delta=4493 => fresh=2, output=2525, reasoning=699 => total=108082
    // Combined Session 1: fresh=6, cache_read=100363, cache_write=104856, output=2681, reasoning=909 => total=208815
    let opus = snap
        .all
        .by_model
        .iter()
        .find(|m| m.model == "anthropic/claude-opus-5-5")
        .expect("anthropic/claude-opus-5-5 attributed from token_usage_record");
    assert_eq!(opus.aggregate.event_count, 2);
    assert_eq!(opus.aggregate.input_tokens, 6);
    assert_eq!(opus.aggregate.cache_read_tokens, 100_363);
    assert_eq!(opus.aggregate.cache_write_tokens, 104_856);
    assert_eq!(opus.aggregate.output_tokens, 2_681);
    assert_eq!(opus.aggregate.reasoning_tokens, 909);
    assert_eq!(opus.aggregate.total_tokens, 208_815);
    assert!(
        opus.aggregate.effective_cost_usd > 0.0,
        "anthropic/claude-opus-5-5 should be priced via normalized slug"
    );

    // Verify Session 2 (archived_sessions) + Session 3 (profile home) both counted under `gpt-6.1-terra`.
    let terra = snap
        .all
        .by_model
        .iter()
        .find(|m| m.model == "gpt-6.1-terra")
        .expect("gpt-6.1-terra from archived_sessions and profile");
    assert_eq!(terra.aggregate.event_count, 2);
    assert_eq!(terra.aggregate.total_tokens, 1_200 + 550);
}

#[test]
fn all_providers_external_logs_and_env_overrides_are_discovered_and_parsed() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let data_dir = temp.path().join("data");
    let claude_a = temp.path().join("claude-a");
    let claude_b = temp.path().join("claude-b");
    let gemini_home = temp.path().join("gemini-home");
    let opencode_custom = temp.path().join("opencode-custom");
    let cursor_custom = temp.path().join("cursor-custom");
    let grok_custom = temp.path().join("grok-custom");
    let muse_custom = temp.path().join("muse-custom");

    // 1. Claude: CLAUDE_CONFIG_DIR (comma-separated) + ~/.config/claude/projects + subagent dedup.
    fs::create_dir_all(claude_a.join("projects/p1/s1/subagents")).unwrap();
    fs::create_dir_all(claude_b.join("projects/p2")).unwrap();
    fs::create_dir_all(home.join(".config/claude/projects/p3")).unwrap();
    let claude_msg = r#"{"type":"assistant","timestamp":"2026-12-10T10:00:00Z","sessionId":"s1","requestId":"req-1","message":{"id":"msg-1","model":"claude-sonnet-4-5","usage":{"input_tokens":100,"cache_read_input_tokens":500,"cache_creation_input_tokens":200,"cache_creation":{"ephemeral_5m_input_tokens":150,"ephemeral_1h_input_tokens":50},"output_tokens":80}}}"#;
    fs::write(
        claude_a.join("projects/p1/s1/subagents/agent-1.jsonl"),
        format!("{claude_msg}\n"),
    )
    .unwrap();
    // Duplicate of same message in claude-b must dedup cleanly.
    fs::write(
        claude_b.join("projects/p2/dup.jsonl"),
        format!("{claude_msg}\n"),
    )
    .unwrap();
    fs::write(
        home.join(".config/claude/projects/p3/xdg.jsonl"),
        r#"{"type":"assistant","timestamp":"2026-12-10T10:05:00Z","sessionId":"s3","requestId":"req-3","message":{"id":"msg-3","model":"claude-sonnet-4-5","usage":{"input_tokens":50,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"output_tokens":25}}}"#.to_owned() + "\n",
    )
    .unwrap();

    // 2. Gemini CLI via GEMINI_CLI_HOME.
    fs::create_dir_all(gemini_home.join(".gemini/tmp/hash1/chats")).unwrap();
    fs::write(
        gemini_home.join(".gemini/tmp/hash1/chats/chat-1.json"),
        r#"{"sessionId":"gem-1","model":"gemini-2.5-pro","messages":[{"role":"model","id":"g1","timestamp":"2026-12-10T11:00:00Z","tokens":{"input":300,"cached":100,"output":40,"thoughts":10}}]}"#,
    )
    .unwrap();

    // 3. OpenCode via OPENCODE_DATA_DIR.
    fs::create_dir_all(opencode_custom.join("storage/message/s1")).unwrap();
    fs::write(
        opencode_custom.join("storage/message/s1/m1.json"),
        r#"{"id":"oc-1","role":"assistant","sessionID":"oc-sess","modelID":"gpt-5.4","time":{"created":1796904000000},"tokens":{"input":120,"output":30,"reasoning":0,"cache":{"read":40,"write":10}}}"#,
    )
    .unwrap();

    // 4. Cursor via CURSOR_CONFIG_DIR.
    fs::create_dir_all(cursor_custom.join("usage")).unwrap();
    fs::write(
        cursor_custom.join("usage/u1.jsonl"),
        r#"{"id":"cur-1","sessionId":"cur-sess","model":"claude-sonnet-4-5","timestamp":"2026-12-10T12:00:00Z","usage":{"inputTokens":90,"cacheReadTokens":10,"outputTokens":20}}"#.to_owned() + "\n",
    )
    .unwrap();

    // 5. Grok via GROK_HOME: real `_x.ai/session/update` `turn_completed` with `modelUsage` + `costUsdTicks`,
    //    plus non-usage `chat_history.jsonl` that must be skipped.
    fs::create_dir_all(grok_custom.join("sessions/proj/gs1")).unwrap();
    fs::write(
        grok_custom.join("sessions/proj/gs1/chat_history.jsonl"),
        r#"{"type":"user","content":"ignore me"}"#.to_owned() + "\n",
    )
    .unwrap();
    fs::write(
        grok_custom.join("sessions/proj/gs1/updates.jsonl"),
        r#"{"method":"_x.ai/session/update","timestamp":1796907600,"params":{"sessionId":"grok-s1","_meta":{"agentTimestampMs":1796907600000},"update":{"sessionUpdate":"turn_completed","prompt_id":"p-1","usage":{"inputTokens":35271,"outputTokens":93,"totalTokens":35364,"cachedReadTokens":23424,"cacheCreationTokens":0,"reasoningTokens":45,"costUsdTicks":61138800,"modelUsage":{"grok-4.6-build":{"inputTokens":35271,"outputTokens":93,"totalTokens":35364,"cachedReadTokens":23424,"cacheCreationTokens":0,"reasoningTokens":45,"costUsdTicks":61138800}}}}}}"#.to_owned() + "\n",
    )
    .unwrap();

    // 6. Muse via MUSE_HOME (`session.jsonl` `model_completed` + `automated_review_completed`).
    fs::create_dir_all(muse_custom.join("sessions/m1")).unwrap();
    fs::write(
        muse_custom.join("sessions/m1/session.jsonl"),
        r#"{"schema_version":1,"record_type":"event","payload_type":"runtime.session","payload_schema_version":1,"id":"mu-1","recorded_at":1796911200000000,"stream":{"kind":"session","id":"muse-s1"},"payload":{"event":{"kind":"model_completed","model":"gpt-5.4","usage":{"input_tokens":500,"cache_read_tokens":200,"cache_write_tokens":50,"output_tokens":100,"reasoning_tokens":30}}}}"#.to_owned() + "\n",
    )
    .unwrap();

    let claude_env = format!(
        "{}, {}",
        claude_a.to_string_lossy(),
        claude_b.to_string_lossy()
    );
    let env_map: Vec<(&str, String)> = vec![
        ("CLAUDE_CONFIG_DIR", claude_env),
        (
            "GEMINI_CLI_HOME",
            gemini_home.to_string_lossy().into_owned(),
        ),
        (
            "OPENCODE_DATA_DIR",
            opencode_custom.to_string_lossy().into_owned(),
        ),
        (
            "CURSOR_CONFIG_DIR",
            cursor_custom.to_string_lossy().into_owned(),
        ),
        ("GROK_HOME", grok_custom.to_string_lossy().into_owned()),
        ("MUSE_HOME", muse_custom.to_string_lossy().into_owned()),
    ];
    let cfg = UsageLedgerConfig::new(&home, Some(data_dir.clone())).with_env(|k| {
        env_map
            .iter()
            .find(|(ek, _)| *ek == k)
            .map(|(_, v)| v.clone())
    });

    let mut ledger = UsageLedger::open(cfg.clone());
    ledger.scan().unwrap();

    // 7. Persisted direct event (e.g. custom ACP / fx engine) must survive DB reopen!
    let direct_ts = chrono::DateTime::parse_from_rfc3339("2026-12-10T14:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    ledger.record_event(UsageEvent {
        provider: UsageProvider::Other,
        model: "custom-acp-model".to_owned(),
        session_id: "thr_custom_1".to_owned(),
        dedup_key: Some("host-run:thr_custom_1:run_1".to_owned()),
        timestamp: Some(direct_ts),
        tokens: TokenCounts {
            input_tokens: 700,
            cache_read_tokens: 100,
            cache_write_tokens: 0,
            cache_write_5m_tokens: None,
            cache_write_1h_tokens: None,
            output_tokens: 200,
            reasoning_tokens: 0,
        },
        reported_cost_usd: Some(0.05),
        accepted: true,
        credential_header_id: None,
    });
    let snap_before_reopen = ledger.snapshot_at(direct_ts);
    drop(ledger);

    // Reopen fresh from SQLite: every provider + persisted direct event must match bit-for-bit.
    let reopened = UsageLedger::open(cfg);
    let snap = reopened.snapshot_at(direct_ts);
    assert_eq!(snap, snap_before_reopen);

    // Claude: 2 unique events (msg-1 deduped across claude_a & claude_b + msg-3 from ~/.config/claude)
    let claude_row = snap
        .all
        .by_provider
        .iter()
        .find(|p| p.provider == UsageProvider::Claude)
        .expect("Claude provider present");
    assert_eq!(claude_row.aggregate.event_count, 2);
    assert_eq!(claude_row.aggregate.total_tokens, 880 + 75);

    // Gemini via GEMINI_CLI_HOME: 200 fresh + 100 cached + 40 out + 10 thoughts = 350
    let gemini_row = snap
        .all
        .by_provider
        .iter()
        .find(|p| p.provider == UsageProvider::Gemini)
        .expect("Gemini provider present");
    assert_eq!(gemini_row.aggregate.total_tokens, 350);

    // OpenCode via OPENCODE_DATA_DIR: 120 + 40 + 10 + 30 = 200
    let oc_row = snap
        .all
        .by_provider
        .iter()
        .find(|p| p.provider == UsageProvider::OpenCode)
        .expect("OpenCode provider present");
    assert_eq!(oc_row.aggregate.total_tokens, 200);

    // Cursor via CURSOR_CONFIG_DIR: 90 + 10 + 20 = 120
    let cur_row = snap
        .all
        .by_provider
        .iter()
        .find(|p| p.provider == UsageProvider::Cursor)
        .expect("Cursor provider present");
    assert_eq!(cur_row.aggregate.total_tokens, 120);

    // Grok via GROK_HOME updates.jsonl `turn_completed`:
    // fresh=35271-23424=11847, cached=23424, reasoning=45, output=93-45=48 => total=35364
    // costUsdTicks=61138800 / 1e10 = $0.00611388
    let grok_row = snap
        .all
        .by_provider
        .iter()
        .find(|p| p.provider == UsageProvider::Grok)
        .expect("Grok provider present");
    assert_eq!(grok_row.aggregate.event_count, 1);
    assert_eq!(grok_row.aggregate.input_tokens, 11_847);
    assert_eq!(grok_row.aggregate.cache_read_tokens, 23_424);
    assert_eq!(grok_row.aggregate.output_tokens, 48);
    assert_eq!(grok_row.aggregate.reasoning_tokens, 45);
    assert_eq!(grok_row.aggregate.total_tokens, 35_364);
    assert!(
        (grok_row.aggregate.reported_cost_usd.unwrap_or(0.0) - 0.00611388).abs() < 1e-9,
        "expected exact Grok costUsdTicks USD conversion, got {:?}",
        grok_row.aggregate.reported_cost_usd
    );

    // Other: Muse (250 fresh + 200 cr + 50 cw + 70 out + 30 reas = 600) + persisted direct (1000) = 1600
    let other_row = snap
        .all
        .by_provider
        .iter()
        .find(|p| p.provider == UsageProvider::Other)
        .expect("Muse + persisted direct events under Other");
    assert_eq!(other_row.aggregate.event_count, 2);
    assert_eq!(other_row.aggregate.total_tokens, 1_600);
}

#[test]
fn antigravity_never_discovers_or_reads_auth_or_credential_files() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let ag_root = home.join(".antigravity");
    let gemini_ag = home.join(".gemini/antigravity");
    fs::create_dir_all(ag_root.join("conversations")).unwrap();
    fs::create_dir_all(gemini_ag.join("conversations")).unwrap();
    fs::create_dir_all(ag_root.join("auth")).unwrap();

    // Synthetic files with sensitive auth/credential names containing valid usage JSONL — MUST NEVER be opened or scanned!
    let valid_usage = r#"{"id":"secret-1","sessionId":"s-auth","model":"gemini-3-pro","timestamp":"2026-12-10T10:00:00Z","usage":{"inputTokens":999,"outputTokens":111}}"#.to_owned() + "\n";
    fs::write(ag_root.join("auth.jsonl"), &valid_usage).unwrap();
    fs::write(ag_root.join("oauth_tokens.jsonl"), &valid_usage).unwrap();
    fs::write(ag_root.join("credentials.jsonl"), &valid_usage).unwrap();
    fs::write(ag_root.join("auth/account.jsonl"), &valid_usage).unwrap();
    fs::write(ag_root.join("auth.db"), b"not-a-db").unwrap();
    fs::write(gemini_ag.join("conversations/auth.db"), b"not-a-db").unwrap();
    fs::write(gemini_ag.join("conversation_summaries.db"), b"not-a-db").unwrap();

    // Symlink named `normal.jsonl` pointing to `credentials.jsonl` inside root must ALSO be rejected!
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        ag_root.join("credentials.jsonl"),
        ag_root.join("normal.jsonl"),
    )
    .unwrap();

    let mut ledger = UsageLedger::in_memory(UsageLedgerConfig::new(&home, None));
    let stats = ledger.scan().unwrap();
    assert_eq!(
        stats.files_discovered, 0,
        "auth/credential files and symlinks to them must never be discovered"
    );
    assert_eq!(stats.events_added, 0);
}

#[test]
fn opencode_parser_retains_positive_cost_zero_token_records_and_drops_empty_zero_cost() {
    use super::provider_scanners::parse_opencode_message_value;

    let paid_zero_tokens = serde_json::json!({
        "id": "msg-paid-zero",
        "sessionID": "ses-1",
        "role": "assistant",
        "providerID": "openai",
        "modelID": "gpt-5.4",
        "cost": 0.42,
        "time": { "created": 1_766_000_000_000i64 },
        "tokens": { "input": 0, "output": 0, "reasoning": 0, "cache": { "read": 0, "write": 0 } }
    });
    let parsed = parse_opencode_message_value(&paid_zero_tokens, None, None, None, None)
        .expect("positive-cost zero-token record must be retained");
    assert!(parsed.tokens.is_zero());
    assert_eq!(parsed.reported_cost_usd, Some(0.42));
    assert_eq!(parsed.dedup_key.as_deref(), Some("opencode:msg-paid-zero"));

    let empty_zero_cost = serde_json::json!({
        "id": "msg-empty",
        "sessionID": "ses-1",
        "role": "assistant",
        "providerID": "opencode",
        "modelID": "model-free",
        "cost": 0.0,
        "time": { "created": 1_766_000_000_000i64 },
        "tokens": { "input": 0, "output": 0, "reasoning": 0, "cache": { "read": 0, "write": 0 } }
    });
    assert!(
        parse_opencode_message_value(&empty_zero_cost, None, None, None, None).is_none(),
        "zero-token zero-cost noise record must still be dropped"
    );
}

#[test]
fn deleted_sqlite_db_archive_survives_unix_inode_reuse_and_preserves_wal_updates() {
    use super::archive::find_matching_cursor;
    use super::archive::probe_file_identity;
    use rusqlite::Connection;

    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let oc_dir = home.join(".local").join("share").join("opencode");
    fs::create_dir_all(&oc_dir).unwrap();
    let db_path = oc_dir.join("opencode.db");
    let now_ms = Utc::now().timestamp_millis();

    let create_opencode_db = |path: &Path, msg_id: &str, input: u64, output: u64| {
        let conn = Connection::open(path).unwrap();
        conn.execute(
            "CREATE TABLE IF NOT EXISTS message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT)",
            [],
        )
        .unwrap();
        let data = serde_json::json!({
            "role": "assistant",
            "providerID": "openai",
            "modelID": "gpt-5.4",
            "tokens": { "input": input, "output": output, "reasoning": 0, "cache": { "read": 0, "write": 0 } }
        })
        .to_string();
        conn.execute(
            "INSERT INTO message (id, session_id, time_created, data) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![msg_id, "ses-1", now_ms, data],
        )
        .unwrap();
    };

    // 1. Scan initial SQLite DB and verify legitimate append/WAL update on the same DB works.
    create_opencode_db(&db_path, "m-old-1", 100, 50);
    let mut ledger = UsageLedger::in_memory(UsageLedgerConfig::new(&home, None));
    ledger.scan().unwrap();
    assert_eq!(ledger.snapshot_local().all.totals.total_tokens, 150);

    {
        let cursor = ledger
            .cursor_store()
            .files
            .values()
            .next()
            .expect("active sqlite cursor");
        assert!(
            cursor.head_len > 0,
            "sqlite cursor must persist non-zero head_len identity"
        );
        assert!(
            cursor
                .head_hash
                .as_deref()
                .is_some_and(|h| h.starts_with("sqlite-id:")),
            "sqlite cursor must persist sqlite-id digest: {:?}",
            cursor.head_hash
        );
    }

    // Legitimate WAL append to the same active DB must be detected and accumulated while `-wal`
    // is live, and stay intact after the connection closes and checkpoints.
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        let data = serde_json::json!({
            "role": "assistant",
            "providerID": "openai",
            "modelID": "gpt-5.4",
            "tokens": { "input": 40, "output": 10, "reasoning": 0, "cache": { "read": 0, "write": 0 } }
        })
        .to_string();
        conn.execute(
            "INSERT INTO message (id, session_id, time_created, data) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["m-old-2", "ses-1", now_ms + 1_000, data],
        )
        .unwrap();
        ledger.scan().unwrap();
        assert_eq!(ledger.snapshot_local().all.totals.total_tokens, 200);
    }
    ledger.scan().unwrap();
    assert_eq!(ledger.snapshot_local().all.totals.total_tokens, 200);

    // 2. Delete the SQLite DB (and sidecars) -> archived into `archived_files`.
    for suffix in ["", "-wal", "-shm"] {
        let mut os = db_path.as_os_str().to_os_string();
        os.push(suffix);
        let _ = fs::remove_file(PathBuf::from(os));
    }
    ledger.scan().unwrap();
    assert_eq!(ledger.snapshot_local().all.totals.total_tokens, 200);
    assert_eq!(ledger.cursor_store().archived_files.len(), 1);

    // 3. Create a brand-new SQLite DB with the same schema and different events, then force its
    //    exact `(dev, inode)` onto the archived cursor to deterministically simulate Unix inode
    //    reuse regardless of filesystem allocator behavior.
    create_opencode_db(&db_path, "m-new-1", 300, 100);
    let new_probe =
        probe_file_identity(&db_path, UsageProvider::OpenCode).expect("probe new sqlite db");
    let mut store = ledger.cursor_store().clone();
    store.archived_files[0].inode = Some(12345);
    store.archived_files[0].dev = Some(67);
    {
        let meta = fs::metadata(&db_path).unwrap();
        let (actual_inode, actual_dev) = super::scanner::extract_file_identity(&meta);
        store.archived_files[0].inode = actual_inode;
        store.archived_files[0].dev = actual_dev;
        // Ensure offset <= new file_len so Pass 1 reaches head_hash_matches.
        store.archived_files[0].offset = meta.len();
    }
    assert_eq!(
        find_matching_cursor(&store.archived_files, &new_probe, &db_path),
        None,
        "newly created SQLite DB reusing a deleted DB's inode must NOT match archived cursor"
    );

    // Also verify a legacy unverified SQLite archive (`head_len == 0`, `sqlite-wal:...`) cannot
    // falsely match a newly created DB on inode reuse.
    let mut legacy_cursor = store.archived_files[0].clone();
    legacy_cursor.head_len = 0;
    legacy_cursor.head_hash = Some("sqlite-wal:none".into());
    assert_eq!(
        find_matching_cursor(&[legacy_cursor], &new_probe, &db_path),
        None,
        "legacy archived SQLite cursor with head_len=0 must never falsely match on inode reuse"
    );

    // Full end-to-end scan with forced same-inode archived cursor preserves both old & new totals!
    let mut patched_ledger = UsageLedger::in_memory(UsageLedgerConfig::new(&home, None));
    patched_ledger.store = store;
    patched_ledger.scan().unwrap();
    assert_eq!(
        patched_ledger.snapshot_local().all.totals.total_tokens,
        200 + 400,
        "archived deleted-DB usage totals (200) must survive alongside newly created DB totals (400)"
    );
}

#[test]
fn a_shared_folder_gets_a_rollback_journal() {
    let dir = tempfile::tempdir().unwrap();
    goat2_host_kit::sqlite_journal::testing::opens_in_rollback(
        dir.path(),
        "usage.sqlite3",
        |dir| {
            super::ledger_db::LedgerDb::open(&dir.join("usage.json")).unwrap();
        },
    );
}

/// A second Codex account's sessions live in its private home, which can link its sessions folder
/// to the shared one: that folder is scanned once.
#[test]
fn codex_dirs_include_private_homes_once() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let data = dir.path().join("data");
    let homes = data.join("provider-homes");
    let shared = home.join(".codex/sessions");
    for folder in [
        shared.clone(),
        homes.join("codex_2/sessions"),
        homes.join("codex_2/archived_sessions"),
        homes.join("codex_3"),
        homes.join("empty"),
    ] {
        fs::create_dir_all(folder).unwrap();
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&shared, homes.join("codex_3/sessions")).unwrap();
        std::os::unix::fs::symlink(homes.join("codex_2"), homes.join("linked")).unwrap();
    }
    let dirs = UsageLedgerConfig::new(&home, Some(data)).effective_codex_dirs();
    assert_eq!(
        dirs,
        [
            shared,
            home.join(".codex/archived_sessions"),
            homes.join("codex_2/sessions"),
            homes.join("codex_2/archived_sessions"),
        ]
    );
}
