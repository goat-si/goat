//! Claude 5.6 rates (2026-12-22): lower input and output prices and cache reads at 5% of the input rate.

use super::*;

fn assert_approx(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-9,
        "expected {expected}, got {actual}"
    );
}

/// (input, output, reasoning, cache read, 5 minute write, 1 hour write) per million tokens.
fn rates(model: &str) -> [f64; 6] {
    let found = lookup_pricing(model).unwrap_or_else(|| panic!("no pricing for {model}"));
    assert_eq!(found.provider, UsageProvider::Claude);
    [
        found.input_per_million,
        found.output_per_million,
        found.reasoning_per_million,
        found.cache_read_per_million,
        found.cache_write_per_million,
        found.cache_write_1h_per_million.expect("1h write rate"),
    ]
}

fn assert_rates(model: &str, expected: [f64; 6]) {
    for (actual, expected) in rates(model).into_iter().zip(expected) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{model}: expected {expected}, got {actual}"
        );
    }
}

const OPUS_5_6: [f64; 6] = [4.0, 20.0, 20.0, 0.20, 5.0, 8.0];
const SONNET_5_6: [f64; 6] = [2.0, 10.0, 10.0, 0.10, 2.5, 4.0];

#[test]
fn opus_and_sonnet_5_6_rates_hold_under_every_name() {
    for model in [
        "claude-opus-5-6",
        "claude-opus-5.6",
        "claude-opus-5-6[1m]",
        "claude-opus-5-6-20261201",
        "anthropic/claude-opus-5-6",
        "us.anthropic.claude-opus-5-6-v1:0",
        "global.anthropic.claude-opus-5-6-v1[1m]",
        "bedrock/anthropic.claude-opus-5-6-v1:0",
        "claude-opus-5-6@20261201",
        "publishers/anthropic/models/claude-opus-5-6@20261201",
    ] {
        assert_rates(model, OPUS_5_6);
    }
    for model in [
        "claude-sonnet-5-6",
        "claude-sonnet-5.6[1m]",
        "eu.anthropic.claude-sonnet-5-6-v1:0",
        "claude-sonnet-5-6@20261201",
    ] {
        assert_rates(model, SONNET_5_6);
    }
}

#[test]
fn newer_opus_and_sonnet_releases_inherit_the_5_6_rates() {
    assert_rates("claude-opus-6-0", OPUS_5_6);
    assert_rates("us.anthropic.claude-opus-5-7-v1:0", OPUS_5_6);
    assert_rates("claude-sonnet-6-0[1m]", SONNET_5_6);
}

#[test]
fn the_5_5_and_older_claude_rates_match_live_tiers() {
    assert_rates("claude-opus-5-5", OPUS_5_6);
    assert_rates("claude-sonnet-5-5", SONNET_5_6);
    assert_rates("claude-opus-5", [5.0, 25.0, 25.0, 0.50, 6.25, 10.0]);
    assert_rates("claude-opus-4-8", [5.0, 25.0, 25.0, 0.50, 6.25, 10.0]);
    assert_rates("claude-sonnet-4-6", [3.0, 15.0, 15.0, 0.30, 3.75, 6.0]);
}

#[test]
fn a_5_6_turn_costs_the_new_rates() {
    let tokens = TokenCounts {
        input_tokens: 1_000_000,
        cache_read_tokens: 10_000_000,
        cache_write_tokens: 1_000_000,
        cache_write_5m_tokens: Some(600_000),
        cache_write_1h_tokens: Some(400_000),
        output_tokens: 500_000,
        reasoning_tokens: 100_000,
    };
    let opus = estimate_cost("claude-opus-5-6", &tokens).expect("opus 5.6");
    assert_approx(opus.input_usd, 4.0);
    assert_approx(opus.cache_read_usd, 2.0);
    assert_approx(opus.cache_write_usd, 0.6 * 5.0 + 0.4 * 8.0);
    assert_approx(opus.output_usd, 10.0);
    assert_approx(opus.reasoning_usd, 2.0);
    let sonnet = estimate_cost("claude-sonnet-5-6", &tokens).expect("sonnet 5.6");
    assert_approx(sonnet.total_usd, opus.total_usd / 2.0);
}
