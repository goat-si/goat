//! Live-verified pinned pricing table & cache-invalidation tests (2026-12-29).
//!
//! Covers drifted pinned rates, newly added active models, prefix-suffix tier safety
//! (`-contributor`, `-free`, `-cyber`), Claude `x-0` aliases, provider prefix stripping
//! (`meta/`, `x-ai/`), and SQLite rollup/wire-snapshot repricing via `PricingCatalog::fingerprint()`.

use std::fs;

use chrono::DateTime;
use rusqlite::Connection;
use tempfile::TempDir;

use super::super::types::{TokenCounts, UsageEvent, UsageLedgerConfig, UsageProvider};
use super::super::{PricingCatalog, UsageLedger};
use super::*;

fn assert_approx(actual: f64, expected: f64) {
    let diff = (actual - expected).abs();
    assert!(
        diff < 1e-9,
        "expected {expected}, got {actual} (diff {diff})"
    );
}

fn assert_standard(
    model: &str,
    expected_canonical: &str,
    expected_provider: UsageProvider,
    input: f64,
    cache_read: f64,
    cache_write: f64,
    output: f64,
) {
    let found = lookup_pricing(model).unwrap_or_else(|| panic!("missing pricing for {model}"));
    assert_eq!(
        found.canonical_model, expected_canonical,
        "canonical model mismatch for {model}"
    );
    assert_eq!(
        found.provider, expected_provider,
        "provider mismatch for {model}"
    );
    assert_approx(found.input_per_million, input);
    assert_approx(found.cache_read_per_million, cache_read);
    assert_approx(found.cache_write_per_million, cache_write);
    assert_eq!(found.cache_write_1h_per_million, None);
    assert_approx(found.output_per_million, output);
    assert_approx(found.reasoning_per_million, output);
}

fn assert_claude(model: &str, expected_canonical: &str, input: f64, cache_read: f64, output: f64) {
    let found = lookup_pricing(model).unwrap_or_else(|| panic!("missing pricing for {model}"));
    assert_eq!(
        found.canonical_model, expected_canonical,
        "canonical model mismatch for {model}"
    );
    assert_eq!(found.provider, UsageProvider::Claude);
    assert_approx(found.input_per_million, input);
    assert_approx(found.cache_read_per_million, cache_read);
    assert_approx(found.cache_write_per_million, input * 1.25);
    assert_approx(
        found
            .cache_write_1h_per_million
            .expect("Claude 1h write rate"),
        input * 2.0,
    );
    assert_approx(found.output_per_million, output);
    assert_approx(found.reasoning_per_million, output);
}

#[test]
fn drifted_openai_claude_and_grok_rates_match_live_catalog() {
    // OpenAI GPT-6.x drifted rates (with 1.25x cache write per live models.dev)
    assert_standard(
        "gpt-6-luna",
        "gpt-6-luna",
        UsageProvider::Codex,
        0.10,
        0.01,
        0.125,
        0.50,
    );
    assert_standard(
        "gpt-6-astra",
        "gpt-6-astra",
        UsageProvider::Codex,
        10.00,
        1.00,
        12.50,
        50.00,
    );
    assert_standard(
        "gpt-6-sol",
        "gpt-6-sol",
        UsageProvider::Codex,
        2.00,
        0.20,
        2.50,
        10.00,
    );
    assert_standard(
        "gpt-6.1-terra",
        "gpt-6.1-terra",
        UsageProvider::Codex,
        1.00,
        0.05,
        1.25,
        5.00,
    );
    assert_standard(
        "gpt-6.2-sol",
        "gpt-6.2-sol",
        UsageProvider::Codex,
        2.00,
        0.10,
        2.50,
        10.00,
    );
    assert_standard(
        "gpt-6.2-astra",
        "gpt-6.2-astra",
        UsageProvider::Codex,
        8.00,
        0.40,
        10.00,
        40.00,
    );
    assert_standard(
        "gpt-6.3-astra",
        "gpt-6.3-astra",
        UsageProvider::Codex,
        8.00,
        0.40,
        10.00,
        40.00,
    );

    // Claude drifted rates
    assert_claude("claude-opus-5-5", "claude-opus-5-5", 4.00, 0.20, 20.00);
    assert_claude("claude-sonnet-5-5", "claude-sonnet-5-5", 2.00, 0.10, 10.00);
    assert_claude("claude-haiku-5-5", "claude-haiku-5-5", 0.10, 0.01, 0.50);
    assert_claude("claude-fable-5-2", "claude-fable-5-2", 8.00, 0.20, 40.00);

    // Grok 4.7 drifted rate
    assert_standard(
        "grok-4.7",
        "grok-4.7",
        UsageProvider::Grok,
        2.00,
        0.50,
        2.00,
        6.00,
    );
    assert_standard(
        "x-ai/grok-4.7",
        "grok-4.7",
        UsageProvider::Grok,
        2.00,
        0.50,
        2.00,
        6.00,
    );
}

#[test]
fn newly_added_active_models_and_aliases_resolve_with_live_rates() {
    // Anthropic older/fable active models + x-0 / x.0 aliases
    assert_claude("claude-opus-5", "claude-opus-5", 5.00, 0.50, 25.00);
    assert_claude("claude-opus-5-0", "claude-opus-5", 5.00, 0.50, 25.00);
    assert_claude("claude-opus-5.0", "claude-opus-5", 5.00, 0.50, 25.00);
    assert_claude("claude-opus-4-8", "claude-opus-4-8", 5.00, 0.50, 25.00);
    assert_claude("claude-opus-4.8", "claude-opus-4-8", 5.00, 0.50, 25.00);
    assert_claude("claude-sonnet-5", "claude-sonnet-5", 2.00, 0.20, 10.00);
    assert_claude("claude-sonnet-5-0", "claude-sonnet-5", 2.00, 0.20, 10.00);
    assert_claude("claude-sonnet-5.0", "claude-sonnet-5", 2.00, 0.20, 10.00);
    assert_claude("claude-fable-5", "claude-fable-5", 10.00, 1.00, 50.00);
    assert_claude("claude-fable-5-0", "claude-fable-5", 10.00, 1.00, 50.00);
    assert_claude("claude-fable-5-1", "claude-fable-5-1", 10.00, 0.25, 50.00);
    assert_claude("claude-fable-5.1", "claude-fable-5-1", 10.00, 0.25, 50.00);
    assert_claude("claude-opus-4-0", "claude-opus-4", 15.00, 1.50, 75.00);
    assert_claude("claude-opus-4.0", "claude-opus-4", 15.00, 1.50, 75.00);
    assert_claude("claude-sonnet-4-0", "claude-sonnet-4", 3.00, 0.30, 15.00);
    assert_claude("claude-sonnet-4.0", "claude-sonnet-4", 3.00, 0.30, 15.00);

    // xAI Grok 4.6, 4.5, 4.3
    assert_standard(
        "grok-4.6",
        "grok-4.6",
        UsageProvider::Grok,
        2.00,
        0.50,
        2.00,
        6.00,
    );
    assert_standard(
        "grok-4.6-build",
        "grok-4.6",
        UsageProvider::Grok,
        2.00,
        0.50,
        2.00,
        6.00,
    );
    assert_standard(
        "grok-4.5",
        "grok-4.5",
        UsageProvider::Grok,
        2.00,
        0.30,
        2.00,
        6.00,
    );
    assert_standard(
        "grok-4.3",
        "grok-4.3",
        UsageProvider::Grok,
        1.25,
        0.20,
        1.25,
        2.50,
    );
    for grok420 in [
        "grok-4.20-0309-reasoning",
        "grok-4.20-0309-non-reasoning",
        "grok-4.20-multi-agent-0309",
    ] {
        assert_standard(
            grok420,
            grok420,
            UsageProvider::Grok,
            1.25,
            0.20,
            1.25,
            2.50,
        );
    }
    // Pinning grok-4.20-* dated/tiered IDs must not hijack grok-4.8 / grok-5 fallback from grok-4.7.
    assert_standard(
        "grok-4.8",
        "grok-4.7",
        UsageProvider::Grok,
        2.00,
        0.50,
        2.00,
        6.00,
    );
    assert_standard(
        "grok-5",
        "grok-4.7",
        UsageProvider::Grok,
        2.00,
        0.50,
        2.00,
        6.00,
    );

    // OpenAI GPT-5.5, GPT-5.6 family, GPT-6.1-sol
    assert_standard(
        "gpt-5.5",
        "gpt-5.5",
        UsageProvider::Codex,
        5.00,
        0.50,
        5.00,
        30.00,
    );
    assert_standard(
        "gpt-5.6",
        "gpt-5.6",
        UsageProvider::Codex,
        5.00,
        0.50,
        6.25,
        30.00,
    );
    assert_standard(
        "gpt-5.6-sol",
        "gpt-5.6-sol",
        UsageProvider::Codex,
        5.00,
        0.50,
        6.25,
        30.00,
    );
    assert_standard(
        "gpt-5.6-terra",
        "gpt-5.6-terra",
        UsageProvider::Codex,
        2.00,
        0.20,
        2.50,
        12.00,
    );
    assert_standard(
        "gpt-5.6-luna",
        "gpt-5.6-luna",
        UsageProvider::Codex,
        0.20,
        0.02,
        0.25,
        1.20,
    );
    assert_standard(
        "gpt-6.1-sol",
        "gpt-6.1-sol",
        UsageProvider::Codex,
        2.00,
        0.10,
        2.50,
        10.00,
    );

    // Google Gemini Helium & Flash-Lite models
    assert_standard(
        "gemini-helium",
        "gemini-helium",
        UsageProvider::Gemini,
        1.50,
        0.075,
        1.50,
        7.50,
    );
    assert_standard(
        "google/gemini-helium",
        "gemini-helium",
        UsageProvider::Gemini,
        1.50,
        0.075,
        1.50,
        7.50,
    );
    assert_standard(
        "gemini-3.1-flash-lite",
        "gemini-3.1-flash-lite",
        UsageProvider::Gemini,
        0.25,
        0.025,
        0.25,
        1.50,
    );
    assert_standard(
        "gemini-3.5-flash-lite",
        "gemini-3.5-flash-lite",
        UsageProvider::Gemini,
        0.30,
        0.03,
        0.30,
        2.50,
    );
    assert_standard(
        "gemini-4-argon-contributor",
        "gemini-4-argon-contributor",
        UsageProvider::Gemini,
        4.00,
        0.20,
        4.00,
        20.00,
    );

    // Meta / Muse models (bare and meta/-prefixed)
    for model in [
        "muse-spark-1.1",
        "muse-spark-1.2",
        "meta/muse-spark-1.2",
        "muse-spark-1.3",
        "meta/muse-spark-1.3",
    ] {
        let canonical = model.strip_prefix("meta/").unwrap_or(model);
        assert_standard(
            model,
            canonical,
            UsageProvider::Other,
            1.25,
            0.15,
            1.25,
            4.25,
        );
    }
    assert_standard(
        "muse-ember-1.0",
        "muse-ember-1.0",
        UsageProvider::Other,
        0.10,
        0.004,
        0.10,
        0.50,
    );
    assert_standard(
        "muse-ember-1.1",
        "muse-ember-1.1",
        UsageProvider::Other,
        0.07,
        0.002,
        0.07,
        0.35,
    );
    assert_standard(
        "muse-wonder-1.0",
        "muse-wonder-1.0",
        UsageProvider::Other,
        4.00,
        0.20,
        4.00,
        20.00,
    );
}

#[test]
fn distinct_tier_suffixes_contributor_free_and_cyber_never_misprice() {
    // Contributor models are explicitly pinned at $0.10 / $0.002 / $0.20 (not $1.25/$4.25).
    assert_standard(
        "muse-spark-1.2-contributor",
        "muse-spark-1.2-contributor",
        UsageProvider::Other,
        0.10,
        0.002,
        0.10,
        0.20,
    );
    assert_standard(
        "meta/muse-spark-1.2-contributor",
        "muse-spark-1.2-contributor",
        UsageProvider::Other,
        0.10,
        0.002,
        0.10,
        0.20,
    );
    assert_standard(
        "muse-spark-1.3-contributor",
        "muse-spark-1.3-contributor",
        UsageProvider::Other,
        0.10,
        0.002,
        0.10,
        0.20,
    );

    // Free, cyber, unlisted contributor, and compound/unlisted tier suffixes must stay None.
    for unpriced in [
        "muse-spark-1.2-contributor-free",
        "muse-spark-1.3-contributor-free",
        "muse-spark-1.3-preview-free",
        "muse-ember-1.1-free",
        "muse-spark-1.1-contributor",
        "gpt-5.5-cyber",
        "gpt-5.6-cyber",
        "gpt-5.6-astra",
        "claude-opus-4-9",
    ] {
        assert_eq!(
            lookup_pricing(unpriced),
            None,
            "{unpriced} must not fall back to a differently priced base tier"
        );
    }
}

#[test]
fn pricing_catalog_fingerprint_changes_with_pinned_table_and_reprices_stale_db() {
    let legacy_v1_empty_fp = {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(b"pricing-fp-v1:");
        let empty_json = b"{}";
        hasher.update((empty_json.len() as u64).to_le_bytes());
        hasher.update(empty_json);
        hasher.update((empty_json.len() as u64).to_le_bytes());
        hasher.update(empty_json);
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(16);
        for byte in &digest[..8] {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        hex
    };

    let catalog = PricingCatalog::default_offline();
    let current_fp = catalog.fingerprint();
    assert_ne!(
        current_fp, legacy_v1_empty_fp,
        "PricingCatalog::fingerprint() must include pinned_model_pricing() so pinned rate fixes invalidate stale rollups"
    );

    // Simulate a pre-fix SQLite ledger with a stale rollup + stale cached wire snapshot priced at
    // old 25x-drifted gpt-6-luna rates ($2.50/$15.00 => $17.50 for 1M in + 1M out) under legacy fp.
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&data).unwrap();
    let now = DateTime::parse_from_rfc3339("2026-12-29T06:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);

    let cfg = UsageLedgerConfig::new(&home, Some(data.clone()));
    let mut ledger = UsageLedger::open(cfg.clone());
    ledger.record_event(UsageEvent {
        provider: UsageProvider::Codex,
        model: "gpt-6-luna".to_owned(),
        session_id: "sess-luna-reprice".to_owned(),
        dedup_key: Some("luna-reprice-1".to_owned()),
        timestamp: Some(now),
        tokens: TokenCounts {
            input_tokens: 1_000_000,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cache_write_5m_tokens: None,
            cache_write_1h_tokens: None,
            output_tokens: 1_000_000,
            reasoning_tokens: 0,
        },
        reported_cost_usd: None,
        accepted: true,
        credential_header_id: None,
    });
    let initial = ledger.snapshot_at(now);
    // Live gpt-6-luna: 1M * $0.10 + 1M * $0.50 = $0.60
    assert_approx(initial.all.totals.effective_cost_usd, 0.60);
    let initial_wire = super::super::to_wire_snapshot(&initial);
    ledger.save_cached_wire_snapshot(&initial_wire);
    drop(ledger);

    // Positive control: cached wire snapshot is readable under current_fp before tampering.
    assert!(
        UsageLedger::read_cached_wire_snapshot_fast(&cfg).is_some(),
        "cached wire snapshot must be readable when fingerprint matches"
    );

    // Tamper the SQLite DB to mimic pre-fix state: stale 25x cost ($17.50) + legacy v1 fingerprint
    // on both materialized rollups and the persisted wire snapshot cache.
    let stale_pico = 17_500_000_000_000i128.to_le_bytes();
    let db_path = data.join("usage-ledger-cursor.sqlite3");
    let conn = Connection::open(&db_path).expect("open sqlite");
    let updated_rows = conn
        .execute(
            "UPDATE rollup_session_buckets SET estimated_cost_pico = ?1, effective_cost_pico = ?1",
            [stale_pico.as_slice()],
        )
        .expect("write stale rollup cost");
    assert!(updated_rows > 0, "expected materialized rollup row");
    conn.execute(
        "UPDATE meta SET value = ?1 WHERE key IN ('rollup_pricing_fp', 'cached_wire_pricing_fp')",
        [&legacy_v1_empty_fp],
    )
    .expect("write legacy fp");
    drop(conn);

    // Cold fast-paint wire cache must reject the legacy fingerprint.
    assert!(
        UsageLedger::read_cached_wire_snapshot_fast(&cfg).is_none(),
        "stale cached wire snapshot with legacy fingerprint must be rejected"
    );

    // Reopening must detect the fingerprint mismatch, rebuild rollups to $0.60, and store current_fp.
    let reopened = UsageLedger::open(cfg);
    let repriced = reopened.snapshot_at(now);
    assert_approx(repriced.all.totals.effective_cost_usd, 0.60);
    drop(reopened);

    let conn = Connection::open(&db_path).expect("reopen sqlite");
    let stored_fp: String = conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'rollup_pricing_fp'",
            [],
            |row| row.get(0),
        )
        .expect("rollup_pricing_fp after rebuild");
    assert_eq!(stored_fp, current_fp);
}
