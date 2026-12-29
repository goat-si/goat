use std::collections::HashSet;

use super::*;

pub(super) fn assert_approx(actual: f64, expected: f64) {
    let diff = (actual - expected).abs();
    assert!(
        diff < 1e-9,
        "expected {expected}, got {actual} (diff {diff})"
    );
}

#[test]
fn pricing_table_invariants() {
    let mut seen = HashSet::new();
    for entry in MODEL_PRICING {
        assert!(
            seen.insert(entry.canonical_model),
            "duplicate canonical model: {}",
            entry.canonical_model
        );
        assert_eq!(
            normalize_model_slug(entry.canonical_model),
            entry.canonical_model,
            "canonical model is not normalized: {}",
            entry.canonical_model
        );
        let resolved = lookup_pricing(entry.canonical_model)
            .unwrap_or_else(|| panic!("missing lookup for {}", entry.canonical_model));
        assert_eq!(resolved.canonical_model, entry.canonical_model);

        assert!(entry.input_per_million.is_finite() && entry.input_per_million >= 0.0);
        assert!(entry.cache_read_per_million.is_finite() && entry.cache_read_per_million >= 0.0);
        assert!(entry.cache_write_per_million.is_finite() && entry.cache_write_per_million >= 0.0);
        assert!(entry.output_per_million.is_finite() && entry.output_per_million >= 0.0);
        assert!(entry.reasoning_per_million.is_finite() && entry.reasoning_per_million >= 0.0);

        if entry.provider == UsageProvider::Claude {
            if entry.canonical_model == "claude-3-haiku" {
                assert_approx(entry.cache_read_per_million, 0.03);
                assert_approx(entry.cache_write_per_million, 0.30);
                assert_approx(entry.cache_write_1h_per_million.unwrap(), 0.50);
            } else {
                // Fable 5.1/5.2 read cache at 2.5%, Opus/Sonnet 5.5/5.6 at 5%, older models at 10%.
                let cache_read = match entry.canonical_model {
                    "claude-fable-5-2" | "claude-fable-5-1" => 0.025,
                    "claude-opus-5-6" | "claude-sonnet-5-6" | "claude-opus-5-5"
                    | "claude-sonnet-5-5" => 0.05,
                    _ => 0.1,
                };
                assert_approx(
                    entry.cache_read_per_million,
                    entry.input_per_million * cache_read,
                );
                assert_approx(
                    entry.cache_write_per_million,
                    entry.input_per_million * 1.25,
                );
                let rate_1h = entry
                    .cache_write_1h_per_million
                    .expect("Claude models must specify 1h cache write rate");
                assert_approx(rate_1h, entry.input_per_million * 2.0);
            }
        }
    }
}

#[test]
fn normalize_slug_strips_prefixes_brackets_and_cloud_suffixes() {
    for (input, expected) in [
        ("  OpenAI/GPT-5.4[1m]  ", "gpt-5.4"),
        ("openai-apikey/gpt-5.3-codex", "gpt-5.3-codex"),
        ("openai.gpt-6-luna[200k]", "gpt-6-luna"),
        (
            "bedrock/us.anthropic.claude-sonnet-4-6-20260217-v1:0",
            "claude-sonnet-4-6-20260217",
        ),
        ("eu.anthropic.claude-opus-4-6-v1", "claude-opus-4-6"),
        ("ap.anthropic.claude-haiku-4-5:0", "claude-haiku-4-5"),
        (
            "global.anthropic.claude-opus-5-5@20260901",
            "claude-opus-5-5",
        ),
        ("google/gemini-2.5-pro@20250605", "gemini-2.5-pro"),
        ("cursor/claude-sonnet-4.6 [1m]", "claude-sonnet-4.6"),
        ("xai/grok-4.7", "grok-4.7"),
        ("x-ai/grok-4.7", "grok-4.7"),
        ("meta/muse-spark-1.2", "muse-spark-1.2"),
        ("   ", ""),
    ] {
        assert_eq!(normalize_model_slug(input), expected, "{input}");
    }
}

fn assert_canonical(cases: &[(&str, &str)]) {
    for &(input, expected) in cases {
        assert_eq!(
            lookup_pricing(input).map(|p| p.canonical_model),
            Some(expected),
            "{input}"
        );
    }
}

#[test]
fn lookup_handles_exact_dated_bedrock_vertex_claude_dots_and_prefixes() {
    assert_canonical(&[
        ("gpt-5.4", "gpt-5.4"),
        ("gpt-5.4-2026-03-05", "gpt-5.4"),
        ("gpt-5-mini-2025-08-07", "gpt-5-mini"),
        ("gpt-5.4-mini-preview", "gpt-5.4-mini"),
        ("openai/gpt-5-mini", "gpt-5-mini"),
        ("claude-sonnet-4.6", "claude-sonnet-4-6"),
        ("claude-opus-4-8", "claude-opus-4-8"),
        ("claude-opus-5.5", "claude-opus-5-5"),
        (
            "anthropic/claude-sonnet-4.6-20260217[1m]",
            "claude-sonnet-4-6",
        ),
        (
            "bedrock/us.anthropic.claude-sonnet-4-6-20260217-v1:0",
            "claude-sonnet-4-6",
        ),
        ("claude-sonnet-4-5@20250929", "claude-sonnet-4-5"),
        ("gemini-2.5-pro-preview-06-05", "gemini-2.5-pro"),
        (
            "gemini-2.5-flash-lite-preview-06-17",
            "gemini-2.5-flash-lite",
        ),
        ("gemini-4-neon", "gemini-4-neon"),
        (
            "gemini-pro-orchestrator-neon",
            "gemini-pro-orchestrator-neon",
        ),
        ("xai/grok-4-fast-reasoning", "grok-4-fast"),
        ("codex-mini-latest", "codex-mini-latest"),
        ("gpt-5-codex-mini", "gpt-5-codex-mini"),
    ]);

    // Non-boundary suffix and unlisted tier/version variants must NOT fall back to
    // a different pricing tier.
    assert!(lookup_pricing("gpt-5x").is_none());
    assert!(lookup_pricing("gpt-5.2-pro").is_none());
    assert!(lookup_pricing("o3-deep-research").is_none());
    assert!(lookup_pricing("claude-opus-4-9").is_none());
    assert!(lookup_pricing("unknown-model").is_none());
    assert!(lookup_pricing("").is_none());
}

#[test]
fn estimate_cost_anthropic_5m_vs_1h_cache_writes() {
    // claude-sonnet-4-6: input $3.00, cache_read $0.30, 5m write $3.75, 1h write $6.00,
    // output $15.00, reasoning $15.00 per 1M tokens.
    let tokens = TokenCounts {
        input_tokens: 1_000_000,
        cache_read_tokens: 2_000_000,
        cache_write_tokens: 1_000_000,
        cache_write_5m_tokens: Some(400_000),
        cache_write_1h_tokens: Some(500_000),
        output_tokens: 500_000,
        reasoning_tokens: 200_000,
    };
    // Remaining 100k cache_write_tokens billed at 5m standard rate ($3.75/M).
    // Cache write total: (500k * $3.75 + 500k * $6.00) / 1M = $1.875 + $3.00 = $4.875.
    let breakdown = estimate_cost("claude-sonnet-4-6", &tokens).expect("known Claude model");
    assert_approx(breakdown.input_usd, 3.0);
    assert_approx(breakdown.cache_read_usd, 0.6);
    assert_approx(breakdown.cache_write_usd, 4.875);
    assert_approx(breakdown.output_usd, 7.5);
    assert_approx(breakdown.reasoning_usd, 3.0);
    assert_approx(breakdown.total_usd, 18.975);
}

#[test]
fn estimate_cost_codex_reasoning_tokens() {
    // gpt-5.3-codex: input $1.75, cache_read $0.175, output $14.00, reasoning $14.00.
    let tokens = TokenCounts {
        input_tokens: 500_000,
        cache_read_tokens: 1_000_000,
        cache_write_tokens: 0,
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        output_tokens: 250_000,
        reasoning_tokens: 500_000,
    };
    let breakdown = estimate_cost("openai/gpt-5.3-codex", &tokens).expect("known Codex model");
    assert_approx(breakdown.input_usd, 0.875);
    assert_approx(breakdown.cache_read_usd, 0.175);
    assert_approx(breakdown.cache_write_usd, 0.0);
    assert_approx(breakdown.output_usd, 3.5);
    assert_approx(breakdown.reasoning_usd, 7.0);
    assert_approx(breakdown.total_usd, 11.55);
}

#[test]
fn calculate_cost_unknown_model_and_reported_cost_sanitization() {
    let tokens = TokenCounts {
        input_tokens: 100_000,
        output_tokens: 50_000,
        ..TokenCounts::default()
    };

    let unknown_no_reported = calculate_cost("mystery-model-9", &tokens, None);
    assert_eq!(unknown_no_reported.estimated_usd, None);
    assert_eq!(unknown_no_reported.reported_usd, None);
    assert_eq!(unknown_no_reported.effective_usd, None);
    assert_eq!(unknown_no_reported.breakdown, None);

    let unknown_with_reported = calculate_cost("mystery-model-9", &tokens, Some(1.23));
    assert_eq!(unknown_with_reported.estimated_usd, None);
    assert_eq!(unknown_with_reported.reported_usd, Some(1.23));
    assert_eq!(unknown_with_reported.effective_usd, Some(1.23));
    assert_eq!(unknown_with_reported.breakdown, None);

    // NaN, infinity, and negative reported costs are rejected and fall back to estimate.
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.01] {
        assert_eq!(sanitize_reported_cost(Some(bad)), None);
        let calc = calculate_cost("gpt-5.4", &tokens, Some(bad));
        assert_eq!(calc.reported_usd, None);
        assert!(calc.estimated_usd.is_some());
        assert_eq!(calc.effective_usd, calc.estimated_usd);
    }

    // Negative zero is normalized to +0.0.
    let zero = sanitize_reported_cost(Some(-0.0)).expect("zero is valid");
    assert!(zero.is_sign_positive());
    assert_approx(zero, 0.0);
}

#[test]
fn verified_5_6_and_6_3_models_and_strictly_newer_frontier_fallback() {
    assert_canonical(&[
        ("claude-opus-5-6", "claude-opus-5-6"),
        ("claude-sonnet-5-6", "claude-sonnet-5-6"),
        ("gpt-6.3-astra", "gpt-6.3-astra"),
        // Strictly newer future releases inherit the previous generation's same-tier pricing.
        ("claude-opus-6-0", "claude-opus-5-6"),
        ("claude-sonnet-6-0", "claude-sonnet-5-6"),
        ("gpt-6.4-astra", "gpt-6.3-astra"),
        ("gemini-5-neon", "gemini-4-neon"),
        ("grok-5", "grok-4.7"),
        ("gpt-6.4-astra-preview", "gpt-6.3-astra"),
    ]);
    // Older unlisted versions and distinct/compound tier suffixes still stay None.
    assert_eq!(lookup_pricing("claude-opus-4-9"), None);
    assert_eq!(lookup_pricing("gpt-6.4-pro"), None);
    assert_eq!(lookup_pricing("gpt-6.4-astra-preview-mini"), None);
    assert_eq!(lookup_pricing("claude-opus-6-0-preview-fast"), None);
    assert_eq!(lookup_pricing("gemini-5-neon-preview-lite"), None);
    assert_eq!(lookup_pricing("grok-5-preview-heavy"), None);
}

#[test]
fn calculate_cost_handles_extreme_token_counts_without_panicking() {
    let huge = TokenCounts {
        input_tokens: u64::MAX,
        cache_read_tokens: u64::MAX,
        cache_write_tokens: u64::MAX,
        cache_write_5m_tokens: Some(u64::MAX),
        cache_write_1h_tokens: Some(u64::MAX),
        output_tokens: u64::MAX,
        reasoning_tokens: u64::MAX,
    };
    let calc = calculate_cost("claude-opus-4-6", &huge, None);
    let total = calc.effective_usd.expect("finite estimate for u64::MAX");
    assert!(total.is_finite() && total > 0.0);
}
