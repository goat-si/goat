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

    // Persisted cursor exists and on Unix has 0o600 permissions.
    let cursor_path = data.join("usage-ledger-cursor.json");
    assert!(cursor_path.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&cursor_path).unwrap().permissions().mode() & 0o777;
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

    // Case C: Delete file -> pruned cleanly on next scan.
    fs::remove_file(&codex_file).unwrap();
    let s4 = ledger.scan().unwrap();
    assert_eq!(s4.files_pruned, 1);
    assert_eq!(ledger.snapshot_at(now).all.totals.event_count, 0);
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

    fs::create_dir_all(&data).unwrap();
    let cursor_path = data.join("usage-ledger-cursor.json");

    // 1. Corrupt JSON bytes.
    fs::write(&cursor_path, b"{not valid cursor json").unwrap();
    let mut ledger = UsageLedger::open(UsageLedgerConfig::new(&home, Some(data.clone())));
    let stats = ledger.scan().unwrap();
    assert_eq!(stats.events_added, 2);

    // 2. Incompatible schema version.
    fs::write(&cursor_path, br#"{"version":999,"files":{}}"#).unwrap();
    let mut ledger2 = UsageLedger::open(UsageLedgerConfig::new(&home, Some(data)));
    let stats2 = ledger2.scan().unwrap();
    assert_eq!(stats2.events_added, 2);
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
