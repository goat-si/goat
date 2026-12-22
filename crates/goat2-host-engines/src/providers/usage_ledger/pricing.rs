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
    ModelPricing {
        canonical_model,
        provider,
        input_per_million,
        cache_read_per_million,
        cache_write_per_million: input_per_million,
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

/// Claude pricing with its own cache-read rate: 5.6 reads its cache at 5% of the input rate, older
/// models at 10%. Cache writes stay at 1.25x (5 minutes) and 2x (1 hour) the input rate.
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
    standard_pricing("gpt-6-luna", UsageProvider::Codex, 2.50, 0.25, 15.00),
    standard_pricing("gpt-6-astra", UsageProvider::Codex, 1.25, 0.125, 10.00),
    standard_pricing("gpt-6-sol", UsageProvider::Codex, 5.00, 0.50, 25.00),
    standard_pricing("gpt-6.1-terra", UsageProvider::Codex, 2.50, 0.25, 15.00),
    standard_pricing("gpt-6.2-sol", UsageProvider::Codex, 5.00, 0.50, 25.00),
    standard_pricing("gpt-6.2-astra", UsageProvider::Codex, 1.25, 0.125, 10.00),
    standard_pricing("gpt-6.3-astra", UsageProvider::Codex, 1.25, 0.125, 10.00),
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
    claude_pricing("claude-opus-5-5", 5.00, 25.00),
    claude_pricing("claude-sonnet-5-5", 3.00, 15.00),
    claude_pricing("claude-haiku-5-5", 1.00, 5.00),
    claude_pricing("claude-fable-5-2", 5.00, 25.00),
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
    standard_pricing("gemini-4-carbon", UsageProvider::Gemini, 1.25, 0.125, 10.00),
    standard_pricing("gemini-4-hydrogen", UsageProvider::Gemini, 0.30, 0.03, 2.50),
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
    standard_pricing("grok-4.7", UsageProvider::Grok, 3.00, 0.75, 15.00),
    standard_pricing("grok-4", UsageProvider::Grok, 3.00, 0.75, 15.00),
    standard_pricing("grok-4-fast", UsageProvider::Grok, 0.20, 0.05, 0.50),
    standard_pricing("grok-4-heavy", UsageProvider::Grok, 10.00, 2.50, 50.00),
    standard_pricing("grok-code-fast-1", UsageProvider::Grok, 0.20, 0.02, 1.50),
    standard_pricing("grok-3", UsageProvider::Grok, 3.00, 0.75, 15.00),
    standard_pricing("grok-3-mini", UsageProvider::Grok, 0.30, 0.075, 0.50),
    standard_pricing("grok-3-fast", UsageProvider::Grok, 5.00, 1.25, 25.00),
    standard_pricing("grok-2", UsageProvider::Grok, 2.00, 0.50, 10.00),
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
    // Never fall back across numeric minor/patch versions (e.g. claude-opus-4-8 -> claude-opus-4,
    // gpt-5.9 -> gpt-5). Dated snapshots like -20260217 or -2026-03-05 are stripped before fallback.
    if first_token.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    !DISALLOWED_FALLBACK_SUFFIX_TOKENS.contains(&first_token)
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
    if let Some(dashed) = claude_dashed.as_deref()
        && let Some(found) = lookup_exact(dashed)
    {
        return Some(found);
    }

    let stripped = strip_date_suffix(&normalized);
    if stripped != normalized
        && let Some(found) = lookup_exact(stripped)
    {
        return Some(found);
    }

    if let Some(dashed) = claude_dashed.as_deref() {
        let dashed_stripped = strip_date_suffix(dashed);
        if dashed_stripped != dashed
            && let Some(found) = lookup_exact(dashed_stripped)
        {
            return Some(found);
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
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn assert_approx(actual: f64, expected: f64) {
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
            assert!(
                entry.cache_read_per_million.is_finite() && entry.cache_read_per_million >= 0.0
            );
            assert!(
                entry.cache_write_per_million.is_finite() && entry.cache_write_per_million >= 0.0
            );
            assert!(entry.output_per_million.is_finite() && entry.output_per_million >= 0.0);
            assert!(entry.reasoning_per_million.is_finite() && entry.reasoning_per_million >= 0.0);

            if entry.provider == UsageProvider::Claude {
                if entry.canonical_model == "claude-3-haiku" {
                    assert_approx(entry.cache_read_per_million, 0.03);
                    assert_approx(entry.cache_write_per_million, 0.30);
                    assert_approx(entry.cache_write_1h_per_million.unwrap(), 0.50);
                } else {
                    // 5.6 reads its cache at 5% of the input rate, older models at 10%.
                    let cache_read = match entry.canonical_model {
                        "claude-opus-5-6" | "claude-sonnet-5-6" => 0.05,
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
        assert_eq!(normalize_model_slug("  OpenAI/GPT-5.4[1m]  "), "gpt-5.4");
        assert_eq!(
            normalize_model_slug("openai-apikey/gpt-5.3-codex"),
            "gpt-5.3-codex"
        );
        assert_eq!(
            normalize_model_slug("openai.gpt-6-luna[200k]"),
            "gpt-6-luna"
        );
        assert_eq!(
            normalize_model_slug("bedrock/us.anthropic.claude-sonnet-4-6-20260217-v1:0"),
            "claude-sonnet-4-6-20260217"
        );
        assert_eq!(
            normalize_model_slug("eu.anthropic.claude-opus-4-6-v1"),
            "claude-opus-4-6"
        );
        assert_eq!(
            normalize_model_slug("ap.anthropic.claude-haiku-4-5:0"),
            "claude-haiku-4-5"
        );
        assert_eq!(
            normalize_model_slug("global.anthropic.claude-opus-5-5@20260901"),
            "claude-opus-5-5"
        );
        assert_eq!(
            normalize_model_slug("google/gemini-2.5-pro@20250605"),
            "gemini-2.5-pro"
        );
        assert_eq!(
            normalize_model_slug("cursor/claude-sonnet-4.6 [1m]"),
            "claude-sonnet-4.6"
        );
        assert_eq!(normalize_model_slug("xai/grok-4.7"), "grok-4.7");
        assert_eq!(normalize_model_slug("   "), "");
    }

    #[test]
    fn lookup_handles_exact_dated_bedrock_vertex_claude_dots_and_prefixes() {
        assert_eq!(
            lookup_pricing("gpt-5.4").map(|p| p.canonical_model),
            Some("gpt-5.4")
        );
        assert_eq!(
            lookup_pricing("gpt-5.4-2026-03-05").map(|p| p.canonical_model),
            Some("gpt-5.4")
        );
        assert_eq!(
            lookup_pricing("gpt-5-mini-2025-08-07").map(|p| p.canonical_model),
            Some("gpt-5-mini")
        );
        assert_eq!(
            lookup_pricing("gpt-5.4-mini-preview").map(|p| p.canonical_model),
            Some("gpt-5.4-mini")
        );
        assert_eq!(
            lookup_pricing("openai/gpt-5-mini").map(|p| p.canonical_model),
            Some("gpt-5-mini")
        );
        assert_eq!(
            lookup_pricing("claude-sonnet-4.6").map(|p| p.canonical_model),
            Some("claude-sonnet-4-6")
        );
        assert_eq!(
            lookup_pricing("claude-opus-5.5").map(|p| p.canonical_model),
            Some("claude-opus-5-5")
        );
        assert_eq!(
            lookup_pricing("anthropic/claude-sonnet-4.6-20260217[1m]").map(|p| p.canonical_model),
            Some("claude-sonnet-4-6")
        );
        assert_eq!(
            lookup_pricing("bedrock/us.anthropic.claude-sonnet-4-6-20260217-v1:0")
                .map(|p| p.canonical_model),
            Some("claude-sonnet-4-6")
        );
        assert_eq!(
            lookup_pricing("claude-sonnet-4-5@20250929").map(|p| p.canonical_model),
            Some("claude-sonnet-4-5")
        );
        assert_eq!(
            lookup_pricing("gemini-2.5-pro-preview-06-05").map(|p| p.canonical_model),
            Some("gemini-2.5-pro")
        );
        assert_eq!(
            lookup_pricing("gemini-2.5-flash-lite-preview-06-17").map(|p| p.canonical_model),
            Some("gemini-2.5-flash-lite")
        );
        assert_eq!(
            lookup_pricing("gemini-4-neon").map(|p| p.canonical_model),
            Some("gemini-4-neon")
        );
        assert_eq!(
            lookup_pricing("gemini-pro-orchestrator-neon").map(|p| p.canonical_model),
            Some("gemini-pro-orchestrator-neon")
        );
        assert_eq!(
            lookup_pricing("xai/grok-4-fast-reasoning").map(|p| p.canonical_model),
            Some("grok-4-fast")
        );
        assert_eq!(
            lookup_pricing("codex-mini-latest").map(|p| p.canonical_model),
            Some("codex-mini-latest")
        );

        assert_eq!(
            lookup_pricing("gpt-5-codex-mini").map(|p| p.canonical_model),
            Some("gpt-5-codex-mini")
        );

        // Non-boundary suffix and unlisted tier/version variants must NOT fall back to
        // a different pricing tier.
        assert!(lookup_pricing("gpt-5x").is_none());
        assert!(lookup_pricing("gpt-5.2-pro").is_none());
        assert!(lookup_pricing("o3-deep-research").is_none());
        assert!(lookup_pricing("claude-opus-4-8").is_none());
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
        assert_eq!(
            lookup_pricing("claude-opus-5-6").map(|p| p.canonical_model),
            Some("claude-opus-5-6")
        );
        assert_eq!(
            lookup_pricing("claude-sonnet-5-6").map(|p| p.canonical_model),
            Some("claude-sonnet-5-6")
        );
        assert_eq!(
            lookup_pricing("gpt-6.3-astra").map(|p| p.canonical_model),
            Some("gpt-6.3-astra")
        );
        // Strictly newer future releases inherit the previous generation's same-tier pricing.
        assert_eq!(
            lookup_pricing("claude-opus-6-0").map(|p| p.canonical_model),
            Some("claude-opus-5-6")
        );
        assert_eq!(
            lookup_pricing("claude-sonnet-6-0").map(|p| p.canonical_model),
            Some("claude-sonnet-5-6")
        );
        assert_eq!(
            lookup_pricing("gpt-6.4-astra").map(|p| p.canonical_model),
            Some("gpt-6.3-astra")
        );
        assert_eq!(
            lookup_pricing("gemini-5-neon").map(|p| p.canonical_model),
            Some("gemini-4-neon")
        );
        assert_eq!(
            lookup_pricing("grok-5").map(|p| p.canonical_model),
            Some("grok-4.7")
        );
        assert_eq!(
            lookup_pricing("gpt-6.4-astra-preview").map(|p| p.canonical_model),
            Some("gpt-6.3-astra")
        );
        // Older unlisted versions and distinct/compound tier suffixes still stay None.
        assert_eq!(lookup_pricing("claude-opus-4-8"), None);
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
}

#[cfg(test)]
#[path = "pricing_claude_5_6_tests.rs"]
mod claude_5_6_tests;
