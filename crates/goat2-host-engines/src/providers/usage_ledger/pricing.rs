//! Model pricing table, slug normalization, and USD cost calculation for the Usage Ledger.

use serde::{Deserialize, Serialize};

#[path = "pricing_fallback.rs"]
mod fallback;

pub use super::pricing_catalog::{
    CatalogModelPricing, ContextTierPricing, CurlPricingFetcher, DEFAULT_LITELLM_PRICING_URL,
    DEFAULT_PRICING_CACHE_TTL, ModelPriceOverride, PricingCacheFile, PricingCatalog,
    PricingCatalogStatus, PricingFetcher, PricingOverridesFile, calculate_cost_with_catalog,
    estimate_cost_with_catalog, parse_litellm_catalog,
};
use super::types::{TokenCounts, UsageProvider};

const TOKENS_PER_MILLION: f64 = 1_000_000.0;

/// Provider and router prefixes stripped iteratively during slug normalization.
const PROVIDER_PREFIXES: &[&str] = &[
    "publishers/anthropic/models/",
    "publishers/google/models/",
    "global.anthropic.",
    "us.anthropic.",
    "eu.anthropic.",
    "ap.anthropic.",
    "openai-apikey/",
    "anthropic/",
    "anthropic.",
    "bedrock/",
    "openai/",
    "openai.",
    "google/",
    "cursor/",
    "models/",
    "meta/",
    "x-ai/",
    "xai/",
];

/// Per-million-token USD pricing for a canonical model slug.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPricing {
    pub canonical_model: &'static str,
    pub provider: UsageProvider,
    pub input_per_million: f64,
    pub cache_read_per_million: f64,
    pub cache_write_per_million: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write_1h_per_million: Option<f64>,
    pub output_per_million: f64,
    pub reasoning_per_million: f64,
}

/// Per-bucket USD cost breakdown computed from a [`ModelPricing`] entry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostBreakdown {
    pub input_usd: f64,
    pub cache_read_usd: f64,
    pub cache_write_usd: f64,
    pub output_usd: f64,
    pub reasoning_usd: f64,
    pub total_usd: f64,
}

/// Combined estimated, reported, and effective USD cost for a usage event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostCalculation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub breakdown: Option<CostBreakdown>,
}

const fn standard_pricing(
    canonical_model: &'static str,
    provider: UsageProvider,
    input_per_million: f64,
    cache_read_per_million: f64,
    output_per_million: f64,
) -> ModelPricing {
    standard_pricing_with_cache_write(
        canonical_model,
        provider,
        input_per_million,
        cache_read_per_million,
        input_per_million,
        output_per_million,
    )
}

const fn standard_pricing_with_cache_write(
    canonical_model: &'static str,
    provider: UsageProvider,
    input_per_million: f64,
    cache_read_per_million: f64,
    cache_write_per_million: f64,
    output_per_million: f64,
) -> ModelPricing {
    ModelPricing {
        canonical_model,
        provider,
        input_per_million,
        cache_read_per_million,
        cache_write_per_million,
        cache_write_1h_per_million: None,
        output_per_million,
        reasoning_per_million: output_per_million,
    }
}

const fn claude_pricing(
    canonical_model: &'static str,
    input_per_million: f64,
    output_per_million: f64,
) -> ModelPricing {
    claude_pricing_with_cache_read(
        canonical_model,
        input_per_million,
        input_per_million * 0.1,
        output_per_million,
    )
}

/// Claude pricing with its own cache-read rate: Fable 5.1/5.2 read cache at 2.5% of the input
/// rate, Opus/Sonnet 5.5/5.6 at 5%, and older models / Haiku / Opus 5 / Sonnet 5 / Fable 5 at 10%.
/// Cache writes stay at 1.25x (5 minutes) and 2x (1 hour) the input rate.
const fn claude_pricing_with_cache_read(
    canonical_model: &'static str,
    input_per_million: f64,
    cache_read_per_million: f64,
    output_per_million: f64,
) -> ModelPricing {
    ModelPricing {
        canonical_model,
        provider: UsageProvider::Claude,
        input_per_million,
        cache_read_per_million,
        cache_write_per_million: input_per_million * 1.25,
        cache_write_1h_per_million: Some(input_per_million * 2.0),
        output_per_million,
        reasoning_per_million: output_per_million,
    }
}

static MODEL_PRICING: &[ModelPricing] = &[
    // OpenAI / Codex
    standard_pricing("gpt-5.4", UsageProvider::Codex, 2.50, 0.25, 15.00),
    standard_pricing("gpt-5.4-mini", UsageProvider::Codex, 0.75, 0.075, 4.50),
    standard_pricing("gpt-5.4-nano", UsageProvider::Codex, 0.20, 0.02, 1.25),
    standard_pricing("gpt-5.4-pro", UsageProvider::Codex, 30.00, 3.00, 180.00),
    standard_pricing("gpt-5.3-codex", UsageProvider::Codex, 1.75, 0.175, 14.00),
    standard_pricing("gpt-5.2", UsageProvider::Codex, 1.75, 0.175, 14.00),
    standard_pricing("gpt-5.2-codex", UsageProvider::Codex, 1.75, 0.175, 14.00),
    standard_pricing("gpt-5.1", UsageProvider::Codex, 1.25, 0.125, 10.00),
    standard_pricing("gpt-5.1-codex", UsageProvider::Codex, 1.25, 0.125, 10.00),
    standard_pricing(
        "gpt-5.1-codex-mini",
        UsageProvider::Codex,
        0.25,
        0.025,
        2.00,
    ),
    standard_pricing("gpt-5", UsageProvider::Codex, 1.25, 0.125, 10.00),
    standard_pricing("gpt-5-mini", UsageProvider::Codex, 0.25, 0.025, 2.00),
    standard_pricing("gpt-5-nano", UsageProvider::Codex, 0.05, 0.005, 0.40),
    standard_pricing("gpt-5-pro", UsageProvider::Codex, 15.00, 1.50, 120.00),
    standard_pricing("gpt-5-codex", UsageProvider::Codex, 1.25, 0.125, 10.00),
    standard_pricing("gpt-5-codex-mini", UsageProvider::Codex, 0.25, 0.025, 2.00),
    standard_pricing("gpt-5.5", UsageProvider::Codex, 5.00, 0.50, 30.00),
    standard_pricing_with_cache_write("gpt-5.6", UsageProvider::Codex, 5.00, 0.50, 6.25, 30.00),
    standard_pricing_with_cache_write("gpt-5.6-sol", UsageProvider::Codex, 5.00, 0.50, 6.25, 30.00),
    standard_pricing_with_cache_write(
        "gpt-5.6-terra",
        UsageProvider::Codex,
        2.00,
        0.20,
        2.50,
        12.00,
    ),
    standard_pricing_with_cache_write("gpt-5.6-luna", UsageProvider::Codex, 0.20, 0.02, 0.25, 1.20),
    standard_pricing_with_cache_write("gpt-6-luna", UsageProvider::Codex, 0.10, 0.01, 0.125, 0.50),
    standard_pricing_with_cache_write(
        "gpt-6-astra",
        UsageProvider::Codex,
        10.00,
        1.00,
        12.50,
        50.00,
    ),
    standard_pricing_with_cache_write("gpt-6-sol", UsageProvider::Codex, 2.00, 0.20, 2.50, 10.00),
    standard_pricing_with_cache_write("gpt-6.1-sol", UsageProvider::Codex, 2.00, 0.10, 2.50, 10.00),
    standard_pricing_with_cache_write(
        "gpt-6.1-terra",
        UsageProvider::Codex,
        1.00,
        0.05,
        1.25,
        5.00,
    ),
    standard_pricing_with_cache_write("gpt-6.2-sol", UsageProvider::Codex, 2.00, 0.10, 2.50, 10.00),
    standard_pricing_with_cache_write(
        "gpt-6.2-astra",
        UsageProvider::Codex,
        8.00,
        0.40,
        10.00,
        40.00,
    ),
    standard_pricing_with_cache_write(
        "gpt-6.3-astra",
        UsageProvider::Codex,
        8.00,
        0.40,
        10.00,
        40.00,
    ),
    standard_pricing("gpt-4.1", UsageProvider::Codex, 2.00, 0.50, 8.00),
    standard_pricing("gpt-4.1-mini", UsageProvider::Codex, 0.40, 0.10, 1.60),
    standard_pricing("gpt-4.1-nano", UsageProvider::Codex, 0.10, 0.025, 0.40),
    standard_pricing("gpt-4o", UsageProvider::Codex, 2.50, 1.25, 10.00),
    standard_pricing("gpt-4o-mini", UsageProvider::Codex, 0.15, 0.075, 0.60),
    standard_pricing("o1", UsageProvider::Codex, 15.00, 7.50, 60.00),
    standard_pricing("o1-mini", UsageProvider::Codex, 1.10, 0.55, 4.40),
    standard_pricing("o1-pro", UsageProvider::Codex, 150.00, 75.00, 600.00),
    standard_pricing("o3", UsageProvider::Codex, 2.00, 0.50, 8.00),
    standard_pricing("o3-mini", UsageProvider::Codex, 1.10, 0.55, 4.40),
    standard_pricing("o3-pro", UsageProvider::Codex, 20.00, 5.00, 80.00),
    standard_pricing("o4-mini", UsageProvider::Codex, 1.10, 0.275, 4.40),
    standard_pricing("codex-mini-latest", UsageProvider::Codex, 1.50, 0.375, 6.00),
    // Anthropic / Claude
    claude_pricing_with_cache_read("claude-opus-5-6", 4.00, 0.20, 20.00),
    claude_pricing_with_cache_read("claude-sonnet-5-6", 2.00, 0.10, 10.00),
    claude_pricing_with_cache_read("claude-opus-5-5", 4.00, 0.20, 20.00),
    claude_pricing_with_cache_read("claude-sonnet-5-5", 2.00, 0.10, 10.00),
    // Base tier (<=100K input); >100K tier ($0.50/$0.05/$2.50) applies when a remote catalog is active.
    claude_pricing("claude-haiku-5-5", 0.10, 0.50),
    claude_pricing_with_cache_read("claude-fable-5-2", 8.00, 0.20, 40.00),
    claude_pricing_with_cache_read("claude-fable-5-1", 10.00, 0.25, 50.00),
    claude_pricing("claude-fable-5", 10.00, 50.00),
    claude_pricing("claude-opus-5", 5.00, 25.00),
    claude_pricing("claude-sonnet-5", 2.00, 10.00),
    claude_pricing("claude-opus-4-8", 5.00, 25.00),
    claude_pricing("claude-opus-4-7", 5.00, 25.00),
    claude_pricing("claude-opus-4-6", 5.00, 25.00),
    claude_pricing("claude-opus-4-5", 5.00, 25.00),
    claude_pricing("claude-opus-4-1", 15.00, 75.00),
    claude_pricing("claude-opus-4", 15.00, 75.00),
    claude_pricing("claude-sonnet-4-6", 3.00, 15.00),
    claude_pricing("claude-sonnet-4-5", 3.00, 15.00),
    claude_pricing("claude-sonnet-4", 3.00, 15.00),
    claude_pricing("claude-haiku-4-5", 1.00, 5.00),
    claude_pricing("claude-3-7-sonnet", 3.00, 15.00),
    claude_pricing("claude-3-5-sonnet", 3.00, 15.00),
    claude_pricing("claude-3-5-haiku", 0.80, 4.00),
    claude_pricing("claude-3-opus", 15.00, 75.00),
    ModelPricing {
        canonical_model: "claude-3-haiku",
        provider: UsageProvider::Claude,
        input_per_million: 0.25,
        cache_read_per_million: 0.03,
        cache_write_per_million: 0.30,
        cache_write_1h_per_million: Some(0.50),
        output_per_million: 1.25,
        reasoning_per_million: 1.25,
    },
    // Google Gemini / Antigravity
    standard_pricing("gemini-4-neon", UsageProvider::Gemini, 2.00, 0.20, 12.00),
    standard_pricing("gemini-4-argon", UsageProvider::Gemini, 1.25, 0.125, 10.00),
    standard_pricing(
        "gemini-4-argon-contributor",
        UsageProvider::Gemini,
        4.00,
        0.20,
        20.00,
    ),
    standard_pricing("gemini-4-carbon", UsageProvider::Gemini, 1.25, 0.125, 10.00),
    standard_pricing("gemini-4-hydrogen", UsageProvider::Gemini, 0.30, 0.03, 2.50),
    standard_pricing("gemini-helium", UsageProvider::Gemini, 1.50, 0.075, 7.50),
    standard_pricing(
        "gemini-pro-orchestrator-neon",
        UsageProvider::Gemini,
        2.00,
        0.20,
        12.00,
    ),
    standard_pricing(
        "gemini-pro-orchestrator",
        UsageProvider::Gemini,
        2.00,
        0.20,
        12.00,
    ),
    standard_pricing(
        "gemini-pro-orchestrator-argon",
        UsageProvider::Gemini,
        1.25,
        0.125,
        10.00,
    ),
    standard_pricing("gemini-3.8-flash", UsageProvider::Gemini, 0.50, 0.05, 3.00),
    standard_pricing("gemini-3.7-flash", UsageProvider::Gemini, 0.50, 0.05, 3.00),
    standard_pricing("gemini-3.6-flash", UsageProvider::Gemini, 0.50, 0.05, 3.00),
    standard_pricing("gemini-3.5-flash", UsageProvider::Gemini, 0.50, 0.05, 3.00),
    standard_pricing(
        "gemini-3.5-flash-lite",
        UsageProvider::Gemini,
        0.30,
        0.03,
        2.50,
    ),
    standard_pricing(
        "gemini-3.1-flash-lite",
        UsageProvider::Gemini,
        0.25,
        0.025,
        1.50,
    ),
    standard_pricing("gemini-3.1-pro", UsageProvider::Gemini, 2.00, 0.20, 12.00),
    standard_pricing("gemini-3-pro", UsageProvider::Gemini, 2.00, 0.20, 12.00),
    standard_pricing("gemini-3-flash", UsageProvider::Gemini, 0.50, 0.05, 3.00),
    standard_pricing(
        "gemini-3-flash-preview",
        UsageProvider::Gemini,
        0.50,
        0.05,
        3.00,
    ),
    standard_pricing("gemini-2.5-pro", UsageProvider::Gemini, 1.25, 0.125, 10.00),
    standard_pricing("gemini-2.5-flash", UsageProvider::Gemini, 0.30, 0.03, 2.50),
    standard_pricing(
        "gemini-2.5-flash-lite",
        UsageProvider::Gemini,
        0.10,
        0.01,
        0.40,
    ),
    standard_pricing("gemini-2.0-flash", UsageProvider::Gemini, 0.10, 0.025, 0.40),
    standard_pricing(
        "gemini-2.0-flash-lite",
        UsageProvider::Gemini,
        0.075,
        0.01875,
        0.30,
    ),
    standard_pricing("gemini-1.5-pro", UsageProvider::Gemini, 1.25, 0.3125, 5.00),
    standard_pricing(
        "gemini-1.5-flash",
        UsageProvider::Gemini,
        0.075,
        0.01875,
        0.30,
    ),
    // xAI / Grok
    standard_pricing("grok-4.7", UsageProvider::Grok, 2.00, 0.50, 6.00),
    standard_pricing("grok-4.6", UsageProvider::Grok, 2.00, 0.50, 6.00),
    standard_pricing("grok-4.5", UsageProvider::Grok, 2.00, 0.30, 6.00),
    standard_pricing("grok-4.3", UsageProvider::Grok, 1.25, 0.20, 2.50),
    standard_pricing(
        "grok-4.20-0309-reasoning",
        UsageProvider::Grok,
        1.25,
        0.20,
        2.50,
    ),
    standard_pricing(
        "grok-4.20-0309-non-reasoning",
        UsageProvider::Grok,
        1.25,
        0.20,
        2.50,
    ),
    standard_pricing(
        "grok-4.20-multi-agent-0309",
        UsageProvider::Grok,
        1.25,
        0.20,
        2.50,
    ),
    standard_pricing("grok-4", UsageProvider::Grok, 3.00, 0.75, 15.00),
    standard_pricing("grok-4-fast", UsageProvider::Grok, 0.20, 0.05, 0.50),
    standard_pricing("grok-4-heavy", UsageProvider::Grok, 10.00, 2.50, 50.00),
    standard_pricing("grok-code-fast-1", UsageProvider::Grok, 0.20, 0.02, 1.50),
    standard_pricing("grok-3", UsageProvider::Grok, 3.00, 0.75, 15.00),
    standard_pricing("grok-3-mini", UsageProvider::Grok, 0.30, 0.075, 0.50),
    standard_pricing("grok-3-fast", UsageProvider::Grok, 5.00, 1.25, 25.00),
    standard_pricing("grok-2", UsageProvider::Grok, 2.00, 0.50, 10.00),
    // Meta / Muse
    standard_pricing("muse-spark-1.3", UsageProvider::Other, 1.25, 0.15, 4.25),
    standard_pricing(
        "muse-spark-1.3-contributor",
        UsageProvider::Other,
        0.10,
        0.002,
        0.20,
    ),
    standard_pricing("muse-spark-1.2", UsageProvider::Other, 1.25, 0.15, 4.25),
    standard_pricing(
        "muse-spark-1.2-contributor",
        UsageProvider::Other,
        0.10,
        0.002,
        0.20,
    ),
    standard_pricing("muse-spark-1.1", UsageProvider::Other, 1.25, 0.15, 4.25),
    standard_pricing("muse-ember-1.1", UsageProvider::Other, 0.07, 0.002, 0.35),
    standard_pricing("muse-ember-1.0", UsageProvider::Other, 0.10, 0.004, 0.50),
    standard_pricing("muse-wonder-1.0", UsageProvider::Other, 4.00, 0.20, 20.00),
];

/// Normalize a raw model identifier for pricing lookup while preserving date stamps.
///
/// Trims whitespace, lowercases ASCII characters, removes trailing context-window
/// brackets such as `[1m]` or `[200k]`, strips provider/router prefixes iteratively,
/// and strips Vertex (`@...`) and Bedrock (`-v1:0`, `-v1`, `:0`) suffixes.
pub fn normalize_model_slug(raw: &str) -> String {
    let lowered = raw.trim().to_ascii_lowercase();
    let mut slug = lowered.as_str();

    loop {
        let before = slug;
        slug = slug.trim();

        if let Some(without_close) = slug.strip_suffix(']')
            && let Some(open_idx) = without_close.rfind('[')
            && open_idx > 0
        {
            slug = without_close[..open_idx].trim_end();
        }

        for prefix in PROVIDER_PREFIXES {
            if let Some(rest) = slug.strip_prefix(prefix) {
                slug = rest.trim_start();
            }
        }

        if let Some((head, _tail)) = slug.rsplit_once('@')
            && !head.is_empty()
        {
            slug = head.trim_end();
        }

        if let Some(stripped) = strip_bedrock_version_suffix(slug) {
            slug = stripped.trim_end();
        }

        if slug == before {
            break;
        }
    }

    if slug.bytes().any(|b| b.is_ascii_whitespace()) {
        let mut normalized = String::with_capacity(slug.len());
        let mut prev_hyphen = false;
        for ch in slug.chars() {
            if ch.is_ascii_whitespace() {
                if !prev_hyphen && !normalized.is_empty() {
                    normalized.push('-');
                    prev_hyphen = true;
                }
            } else {
                normalized.push(ch);
                prev_hyphen = ch == '-';
            }
        }
        return normalized.trim_end_matches('-').to_string();
    }

    slug.to_string()
}

pub fn canonical_display_alias(slug: &str) -> Option<&'static str> {
    match slug {
        "orchestrator" => Some("gemini-pro-orchestrator"),
        "orchestrator-neon" => Some("gemini-pro-orchestrator-neon"),
        "orchestrator-argon" => Some("gemini-pro-orchestrator-argon"),
        "claude-opus-5-0" => Some("claude-opus-5"),
        "claude-sonnet-5-0" => Some("claude-sonnet-5"),
        "claude-fable-5-0" => Some("claude-fable-5"),
        "claude-opus-4-0" => Some("claude-opus-4"),
        "claude-sonnet-4-0" => Some("claude-sonnet-4"),
        _ => None,
    }
}

fn strip_bedrock_version_suffix(slug: &str) -> Option<&str> {
    if let Some((head, rev)) = slug.rsplit_once(':')
        && !head.is_empty()
        && !rev.is_empty()
        && rev.bytes().all(|b| b.is_ascii_digit())
    {
        return Some(head);
    }

    if let Some((head, ver)) = slug.rsplit_once("-v")
        && !head.is_empty()
        && !ver.is_empty()
        && ver.bytes().all(|b| b.is_ascii_digit())
    {
        return Some(head);
    }

    None
}

pub fn pinned_model_pricing() -> &'static [ModelPricing] {
    MODEL_PRICING
}

pub fn strip_date_suffix(slug: &str) -> &str {
    let bytes = slug.as_bytes();
    if bytes.len() > 11 {
        let start = bytes.len() - 11;
        let tail = &bytes[start..];
        if tail[0] == b'-'
            && tail[1..5].iter().all(u8::is_ascii_digit)
            && tail[5] == b'-'
            && tail[6..8].iter().all(u8::is_ascii_digit)
            && tail[8] == b'-'
            && tail[9..11].iter().all(u8::is_ascii_digit)
        {
            return &slug[..start];
        }
    }

    if bytes.len() > 9 {
        let start = bytes.len() - 9;
        let tail = &bytes[start..];
        if tail[0] == b'-' && tail[1..9].iter().all(u8::is_ascii_digit) {
            return &slug[..start];
        }
    }

    slug
}

pub fn normalize_claude_version_dots(slug: &str) -> Option<String> {
    if !slug.starts_with("claude-") || !slug.contains('.') {
        return None;
    }

    let bytes = slug.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut changed = false;

    for (idx, &byte) in bytes.iter().enumerate() {
        if byte == b'.'
            && idx > 0
            && idx + 1 < bytes.len()
            && bytes[idx - 1].is_ascii_digit()
            && bytes[idx + 1].is_ascii_digit()
        {
            out.push(b'-');
            changed = true;
        } else {
            out.push(byte);
        }
    }

    if changed {
        String::from_utf8(out).ok()
    } else {
        None
    }
}

fn lookup_exact(slug: &str) -> Option<&'static ModelPricing> {
    MODEL_PRICING
        .iter()
        .find(|entry| entry.canonical_model == slug)
}

/// First suffix token that indicates a distinct model tier or product family rather than
/// a release/snapshot tag, so prefix fallback must refuse and return `None`.
const DISALLOWED_FALLBACK_SUFFIX_TOKENS: &[&str] = &[
    "pro",
    "mini",
    "nano",
    "lite",
    "flash",
    "ultra",
    "heavy",
    "max",
    "codex",
    "deep",
    "research",
    "turbo",
    "realtime",
    "audio",
    "image",
    "video",
    "search",
    "embed",
    "embedding",
    "fast",
    "haiku",
    "sonnet",
    "opus",
    "fable",
    "contributor",
    "free",
    "cyber",
    "astra",
    "sol",
    "terra",
    "luna",
];

pub fn is_safe_prefix_suffix(rest: &str) -> bool {
    let Some(first) = rest.as_bytes().first() else {
        return false;
    };
    if !matches!(first, b'-' | b'.' | b'_') {
        return false;
    }
    let after_sep = &rest[1..];
    if after_sep.is_empty() {
        return false;
    }
    let first_token = after_sep.split(['-', '.', '_']).next().unwrap_or_default();
    if first_token.is_empty() {
        return false;
    }
    // Never fall back across numeric minor/patch versions (e.g. claude-opus-4-9 -> claude-opus-4,
    // gpt-5.9 -> gpt-5). Dated snapshots like -20260217 or -2026-03-05 are stripped before fallback.
    if first_token.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    after_sep
        .split(['-', '.', '_'])
        .filter(|tok| !tok.is_empty())
        .all(|tok| !DISALLOWED_FALLBACK_SUFFIX_TOKENS.contains(&tok))
}

fn lookup_longest_prefix(slug: &str) -> Option<&'static ModelPricing> {
    let mut best: Option<&'static ModelPricing> = None;
    for entry in MODEL_PRICING {
        let prefix = entry.canonical_model;
        if let Some(rest) = slug.strip_prefix(prefix)
            && is_safe_prefix_suffix(rest)
            && best.is_none_or(|prev| prefix.len() > prev.canonical_model.len())
        {
            best = Some(entry);
        }
    }
    best
}

/// Look up pricing for a model name using normalization, exact matching, date-stamp
/// stripping, Claude dot-version normalization, and longest boundary-aligned prefix matching.
pub fn lookup_pricing(model: &str) -> Option<&'static ModelPricing> {
    let normalized = normalize_model_slug(model);
    if normalized.is_empty() {
        return None;
    }

    if let Some(found) = lookup_exact(&normalized) {
        return Some(found);
    }

    if let Some(alias) = canonical_display_alias(&normalized)
        && let Some(found) = lookup_exact(alias)
    {
        return Some(found);
    }

    let agy_rate = super::antigravity_proto::antigravity_rate_model(&normalized);
    if agy_rate != normalized
        && let Some(found) = lookup_exact(&agy_rate)
    {
        return Some(found);
    }

    let claude_dashed = normalize_claude_version_dots(&normalized);
    if let Some(dashed) = claude_dashed.as_deref() {
        if let Some(found) = lookup_exact(dashed) {
            return Some(found);
        }
        if let Some(alias) = canonical_display_alias(dashed)
            && let Some(found) = lookup_exact(alias)
        {
            return Some(found);
        }
    }

    let stripped = strip_date_suffix(&normalized);
    if stripped != normalized {
        if let Some(found) = lookup_exact(stripped) {
            return Some(found);
        }
        if let Some(alias) = canonical_display_alias(stripped)
            && let Some(found) = lookup_exact(alias)
        {
            return Some(found);
        }
    }

    if let Some(dashed) = claude_dashed.as_deref() {
        let dashed_stripped = strip_date_suffix(dashed);
        if dashed_stripped != dashed {
            if let Some(found) = lookup_exact(dashed_stripped) {
                return Some(found);
            }
            if let Some(alias) = canonical_display_alias(dashed_stripped)
                && let Some(found) = lookup_exact(alias)
            {
                return Some(found);
            }
        }
    }

    if let Some(dashed) = claude_dashed.as_deref()
        && let Some(found) = lookup_longest_prefix(dashed)
    {
        return Some(found);
    }

    lookup_longest_prefix(&normalized).or_else(|| {
        fallback::lookup_previous_generation_fallback(
            claude_dashed.as_deref().unwrap_or(&normalized),
        )
    })
}

/// Sanitize a log-reported USD cost, accepting only finite non-negative values.
pub fn sanitize_reported_cost(cost: Option<f64>) -> Option<f64> {
    cost.filter(|c| c.is_finite() && *c >= 0.0).map(|c| c + 0.0)
}

pub fn tokens_to_usd(tokens: u64, rate_per_million: f64) -> Option<f64> {
    if !rate_per_million.is_finite() || rate_per_million < 0.0 {
        return None;
    }
    let usd = (tokens as f64 / TOKENS_PER_MILLION) * rate_per_million;
    if usd.is_finite() && usd >= 0.0 {
        Some(usd + 0.0)
    } else {
        None
    }
}

/// Estimate USD cost breakdown for a model and normalized non-overlapping token counts.
pub fn estimate_cost(model: &str, tokens: &TokenCounts) -> Option<CostBreakdown> {
    let pricing = lookup_pricing(model)?;

    let input_usd = tokens_to_usd(tokens.input_tokens, pricing.input_per_million)?;
    let cache_read_usd = tokens_to_usd(tokens.cache_read_tokens, pricing.cache_read_per_million)?;

    let w1h_raw = tokens.cache_write_1h_tokens.unwrap_or(0);
    let w1h = w1h_raw.min(tokens.cache_write_tokens);
    let standard_write_tokens = tokens.cache_write_tokens.saturating_sub(w1h);
    let rate_1h = pricing
        .cache_write_1h_per_million
        .unwrap_or(pricing.cache_write_per_million);

    let cache_write_5m_usd = tokens_to_usd(standard_write_tokens, pricing.cache_write_per_million)?;
    let cache_write_1h_usd = tokens_to_usd(w1h, rate_1h)?;
    let cache_write_usd = cache_write_5m_usd + cache_write_1h_usd;
    if !cache_write_usd.is_finite() || cache_write_usd < 0.0 {
        return None;
    }

    let output_usd = tokens_to_usd(tokens.output_tokens, pricing.output_per_million)?;
    let reasoning_usd = tokens_to_usd(tokens.reasoning_tokens, pricing.reasoning_per_million)?;

    let total_usd = input_usd + cache_read_usd + cache_write_usd + output_usd + reasoning_usd;
    if !total_usd.is_finite() || total_usd < 0.0 {
        return None;
    }

    Some(CostBreakdown {
        input_usd,
        cache_read_usd,
        cache_write_usd,
        output_usd,
        reasoning_usd,
        total_usd,
    })
}

/// Compute combined estimated, reported, and effective USD costs without panicking.
pub fn calculate_cost(
    model: &str,
    tokens: &TokenCounts,
    reported_cost_usd: Option<f64>,
) -> CostCalculation {
    let reported_usd = sanitize_reported_cost(reported_cost_usd);
    let breakdown = estimate_cost(model, tokens);
    let estimated_usd = breakdown.map(|b| b.total_usd);
    let effective_usd = reported_usd.or(estimated_usd);

    CostCalculation {
        estimated_usd,
        reported_usd,
        effective_usd,
        breakdown,
    }
}

#[cfg(test)]
#[path = "pricing_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "pricing_claude_5_6_tests.rs"]
mod claude_5_6_tests;

#[cfg(test)]
#[path = "pricing_live_rates_tests.rs"]
mod live_rates_tests;
