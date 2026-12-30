//! LiteLLM `model_prices_and_context_window.json` parser for [`PricingCatalog`].

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use super::super::pricing::normalize_model_slug;
use super::super::types::UsageProvider;
use super::{CatalogModelPricing, ContextTierPricing};

const TOKENS_PER_MILLION: f64 = 1_000_000.0;

/// First-party provider prefixes in LiteLLM whose pricing wins over cloud/reseller entries
/// when deriving a bare normalized model alias.
const FIRST_PARTY_PREFIXES: &[&str] = &[
    "anthropic",
    "deepseek",
    "gemini",
    "google",
    "meta",
    "mistral",
    "openai",
    "xai",
];

/// Parse a LiteLLM `model_prices_and_context_window.json` payload into normalized
/// [`CatalogModelPricing`] entries, converting per-token rates to per-million-token rates
/// and preserving `_above_<N>k_tokens` context tiers.
pub fn parse_litellm_catalog(json: &str) -> Result<BTreeMap<String, CatalogModelPricing>, String> {
    let value: Value =
        serde_json::from_str(json).map_err(|err| format!("invalid LiteLLM JSON: {err}"))?;
    let Some(root) = value.as_object() else {
        return Err("LiteLLM pricing catalog root must be a JSON object".to_owned());
    };

    let mut table: BTreeMap<String, CatalogModelPricing> = BTreeMap::new();
    // Track alias priority for bare normalized names derived from prefixed keys:
    // priority 3 = unprefixed exact entry, 2 = first-party provider prefix, 1 = reseller/cloud prefix.
    let mut priority_by_key: BTreeMap<String, u8> = BTreeMap::new();

    for (raw_name, raw_entry) in root {
        let Some(entry_obj) = raw_entry.as_object() else {
            continue;
        };
        let exact_key = raw_name.trim().to_ascii_lowercase();
        if exact_key.is_empty() || exact_key == "sample_spec" {
            continue;
        }

        let Some(parsed) = parse_litellm_entry(&exact_key, entry_obj) else {
            continue;
        };

        // Store the exact lowercased key (preserving explicit prefixes like `opencode_go/model`).
        table.insert(exact_key.clone(), parsed.clone());
        priority_by_key.insert(exact_key.clone(), 3);

        // Also index under the normalized bare slug with first-party priority so callers
        // looking up bare model names resolve reliably without reseller markups overwriting
        // first-party rates.
        let normalized = normalize_model_slug(&exact_key);
        if !normalized.is_empty() && normalized != exact_key {
            let incoming_priority = alias_priority(&exact_key, entry_obj);
            let existing_priority = priority_by_key.get(&normalized).copied().unwrap_or(0);
            if incoming_priority > existing_priority {
                let mut bare_entry = parsed;
                bare_entry.canonical_model = normalized.clone();
                table.insert(normalized.clone(), bare_entry);
                priority_by_key.insert(normalized, incoming_priority);
            }
        }
    }

    Ok(table)
}

fn alias_priority(exact_key: &str, entry_obj: &Map<String, Value>) -> u8 {
    if let Some((prefix, _)) = exact_key.split_once('/') {
        if FIRST_PARTY_PREFIXES.contains(&prefix) {
            return 2;
        }
        return 1;
    }
    if let Some(provider) = entry_obj
        .get("litellm_provider")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        && FIRST_PARTY_PREFIXES.contains(&provider.as_str())
    {
        return 2;
    }
    1
}

fn parse_litellm_entry(key: &str, obj: &Map<String, Value>) -> Option<CatalogModelPricing> {
    let input_per_tok = read_non_neg_f64(obj, "input_cost_per_token")?;
    let output_per_tok = read_non_neg_f64(obj, "output_cost_per_token")?;

    let input_per_million = per_token_to_per_million(input_per_tok)?;
    let output_per_million = per_token_to_per_million(output_per_tok)?;

    let cache_read_per_million = match read_optional_non_neg_f64(obj, "cache_read_input_token_cost")
    {
        Ok(Some(v)) => per_token_to_per_million(v)?,
        Ok(None) => input_per_million,
        Err(()) => return None,
    };
    let cache_write_per_million =
        match read_optional_non_neg_f64(obj, "cache_creation_input_token_cost") {
            Ok(Some(v)) => per_token_to_per_million(v)?,
            Ok(None) => input_per_million,
            Err(()) => return None,
        };
    let cache_write_1h_per_million =
        match read_optional_non_neg_f64(obj, "cache_creation_input_token_cost_above_1hr") {
            Ok(Some(v)) => Some(per_token_to_per_million(v)?),
            Ok(None) => None,
            Err(()) => return None,
        };

    let litellm_provider = obj.get("litellm_provider").and_then(Value::as_str);
    let provider = infer_provider(key, litellm_provider);

    let context_tiers = parse_context_tiers(
        obj,
        input_per_million,
        cache_read_per_million,
        cache_write_per_million,
        cache_write_1h_per_million,
        output_per_million,
    );

    Some(CatalogModelPricing {
        canonical_model: key.to_owned(),
        provider,
        input_per_million,
        cache_read_per_million,
        cache_write_per_million,
        cache_write_1h_per_million,
        output_per_million,
        reasoning_per_million: output_per_million,
        context_tiers,
    })
}

fn parse_context_tiers(
    obj: &Map<String, Value>,
    base_input: f64,
    base_cache_read: f64,
    base_cache_write: f64,
    base_cache_write_1h: Option<f64>,
    base_output: f64,
) -> Vec<ContextTierPricing> {
    let mut thresholds: BTreeSet<u64> = BTreeSet::new();
    for key in obj.keys() {
        if let Some(rest) = key.strip_prefix("input_cost_per_token_above_")
            && let Some(digits) = rest.strip_suffix("k_tokens")
            && !digits.is_empty()
            && digits.len() <= 7
            && digits.bytes().all(|b| b.is_ascii_digit())
            && let Ok(k_val) = digits.parse::<u64>()
        {
            thresholds.insert(k_val);
        }
    }

    let mut tiers = Vec::new();
    for k_val in thresholds {
        let suffix = format!("_above_{k_val}k_tokens");
        let input_key = format!("input_cost_per_token{suffix}");
        let Some(tier_input_tok) = read_non_neg_f64(obj, &input_key) else {
            continue;
        };
        let Some(tier_input) = per_token_to_per_million(tier_input_tok) else {
            continue;
        };

        let output_key = format!("output_cost_per_token{suffix}");
        let tier_output = match read_optional_non_neg_f64(obj, &output_key) {
            Ok(Some(v)) => match per_token_to_per_million(v) {
                Some(m) => m,
                None => continue,
            },
            Ok(None) => base_output,
            Err(()) => continue,
        };

        let scale_or_fallback = |base_field: f64| -> f64 {
            if base_input > 0.0 {
                let scaled = (base_field / base_input) * tier_input;
                if scaled.is_finite() && scaled >= 0.0 {
                    return scaled;
                }
            }
            tier_input
        };

        let cache_read_key = format!("cache_read_input_token_cost{suffix}");
        let tier_cache_read = match read_optional_non_neg_f64(obj, &cache_read_key) {
            Ok(Some(v)) => match per_token_to_per_million(v) {
                Some(m) => m,
                None => continue,
            },
            Ok(None) => scale_or_fallback(base_cache_read),
            Err(()) => continue,
        };

        let cache_write_key = format!("cache_creation_input_token_cost{suffix}");
        let tier_cache_write = match read_optional_non_neg_f64(obj, &cache_write_key) {
            Ok(Some(v)) => match per_token_to_per_million(v) {
                Some(m) => m,
                None => continue,
            },
            Ok(None) => scale_or_fallback(base_cache_write),
            Err(()) => continue,
        };

        let cache_write_1h_key = format!("cache_creation_input_token_cost_above_1hr{suffix}");
        let tier_cache_write_1h = match read_optional_non_neg_f64(obj, &cache_write_1h_key) {
            Ok(Some(v)) => match per_token_to_per_million(v) {
                Some(m) => Some(m),
                None => continue,
            },
            Ok(None) => base_cache_write_1h.map(scale_or_fallback),
            Err(()) => continue,
        };

        tiers.push(ContextTierPricing {
            threshold_tokens: k_val.saturating_mul(1_000),
            input_per_million: tier_input,
            cache_read_per_million: tier_cache_read,
            cache_write_per_million: tier_cache_write,
            cache_write_1h_per_million: tier_cache_write_1h,
            output_per_million: tier_output,
            reasoning_per_million: tier_output,
        });
    }

    tiers.sort_by_key(|tier| std::cmp::Reverse(tier.threshold_tokens));
    tiers
}

fn read_non_neg_f64(obj: &Map<String, Value>, key: &str) -> Option<f64> {
    let v = obj.get(key)?.as_f64()?;
    if v.is_finite() && v >= 0.0 {
        Some(v + 0.0)
    } else {
        None
    }
}

fn read_optional_non_neg_f64(obj: &Map<String, Value>, key: &str) -> Result<Option<f64>, ()> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(val) => match val.as_f64() {
            Some(v) if v.is_finite() && v >= 0.0 => Ok(Some(v + 0.0)),
            _ => Err(()),
        },
    }
}

fn per_token_to_per_million(per_token: f64) -> Option<f64> {
    let per_million = per_token * TOKENS_PER_MILLION;
    if per_million.is_finite() && per_million >= 0.0 {
        Some(per_million + 0.0)
    } else {
        None
    }
}

pub(super) fn infer_provider(key: &str, litellm_provider: Option<&str>) -> UsageProvider {
    let prov = litellm_provider
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if prov.contains("anthropic") || key.contains("claude") {
        UsageProvider::Claude
    } else if prov.contains("openai")
        || key.starts_with("openai/")
        || key.starts_with("gpt-")
        || key.starts_with("o1")
        || key.starts_with("o3")
        || key.starts_with("o4")
        || key.starts_with("codex")
    {
        UsageProvider::Codex
    } else if prov.contains("gemini")
        || prov.contains("google")
        || prov.contains("vertex_ai")
        || key.contains("gemini")
    {
        UsageProvider::Gemini
    } else if prov.contains("xai") || key.contains("grok") {
        UsageProvider::Grok
    } else if prov.contains("opencode") || key.starts_with("opencode") {
        UsageProvider::OpenCode
    } else if prov.contains("cursor") || key.starts_with("cursor/") {
        UsageProvider::Cursor
    } else {
        UsageProvider::Other
    }
}
