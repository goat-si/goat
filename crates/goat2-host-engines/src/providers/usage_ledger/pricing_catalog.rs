//! LiteLLM-compatible pricing catalog with pinned offline defaults, optional atomic
//! remote refresh cache, and per-host model price overrides.
//!
//! Resolution precedence:
//! 1. Per-host overrides (`<data_dir>/usage-pricing-overrides.json` / config overrides)
//! 2. Cached / refreshed LiteLLM catalog (`<data_dir>/usage-pricing-cache.json`)
//! 3. Pinned offline default table (`pricing::MODEL_PRICING`)

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::pricing::{
    CostBreakdown, CostCalculation, ModelPricing, canonical_display_alias, is_safe_prefix_suffix,
    lookup_pricing, normalize_claude_version_dots, normalize_model_slug, pinned_model_pricing,
    sanitize_reported_cost, strip_date_suffix, tokens_to_usd,
};
use super::types::{TokenCounts, UsageLedgerConfig, UsageProvider};

/// Default upstream LiteLLM pricing catalog URL.
pub const DEFAULT_LITELLM_PRICING_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";

/// Default cache freshness TTL for the on-disk LiteLLM pricing catalog (24 hours).
pub const DEFAULT_PRICING_CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// On-disk schema version for [`PricingCacheFile`].
pub const PRICING_CACHE_SCHEMA_VERSION: u32 = 1;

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

/// Per-host per-million-token USD price override for a single model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPriceOverride {
    pub input_per_million: f64,
    pub output_per_million: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_per_million: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_per_million: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_1h_per_million: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_per_million: Option<f64>,
}

impl ModelPriceOverride {
    /// Validate that every specified rate is finite and non-negative.
    pub fn validate(&self) -> Result<(), String> {
        validate_rate("inputPerMillion", self.input_per_million)?;
        validate_rate("outputPerMillion", self.output_per_million)?;
        if let Some(v) = self.cache_read_per_million {
            validate_rate("cacheReadPerMillion", v)?;
        }
        if let Some(v) = self.cache_write_per_million {
            validate_rate("cacheWritePerMillion", v)?;
        }
        if let Some(v) = self.cache_write_1h_per_million {
            validate_rate("cacheWrite1hPerMillion", v)?;
        }
        if let Some(v) = self.reasoning_per_million {
            validate_rate("reasoningPerMillion", v)?;
        }
        Ok(())
    }

    fn to_catalog_pricing(&self, canonical_model: String) -> CatalogModelPricing {
        let input = self.input_per_million + 0.0;
        let output = self.output_per_million + 0.0;
        let cache_read = self.cache_read_per_million.unwrap_or(input) + 0.0;
        let cache_write = self.cache_write_per_million.unwrap_or(input) + 0.0;
        let cache_write_1h = self.cache_write_1h_per_million.map(|v| v + 0.0);
        let reasoning = self.reasoning_per_million.unwrap_or(output) + 0.0;
        let provider = infer_provider(&canonical_model, None);
        CatalogModelPricing {
            canonical_model,
            provider,
            input_per_million: input,
            cache_read_per_million: cache_read,
            cache_write_per_million: cache_write,
            cache_write_1h_per_million: cache_write_1h,
            output_per_million: output,
            reasoning_per_million: reasoning,
            context_tiers: Vec::new(),
        }
    }
}

fn validate_rate(field: &str, value: f64) -> Result<(), String> {
    if value.is_finite() && value >= 0.0 {
        Ok(())
    } else {
        Err(format!(
            "pricing override field `{field}` must be a finite non-negative number, got {value}"
        ))
    }
}

/// Prompt-size pricing tier (`_above_<N>k_tokens` in LiteLLM).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextTierPricing {
    /// Prompt token threshold above which this tier applies (strictly greater than).
    pub threshold_tokens: u64,
    pub input_per_million: f64,
    pub cache_read_per_million: f64,
    pub cache_write_per_million: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_1h_per_million: Option<f64>,
    pub output_per_million: f64,
    pub reasoning_per_million: f64,
}

/// Owned pricing specification for a model, supporting optional prompt-size context tiers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModelPricing {
    pub canonical_model: String,
    pub provider: UsageProvider,
    pub input_per_million: f64,
    pub cache_read_per_million: f64,
    pub cache_write_per_million: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_1h_per_million: Option<f64>,
    pub output_per_million: f64,
    pub reasoning_per_million: f64,
    /// Optional context-size tiers sorted descending by `threshold_tokens`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_tiers: Vec<ContextTierPricing>,
}

impl From<&ModelPricing> for CatalogModelPricing {
    fn from(value: &ModelPricing) -> Self {
        Self {
            canonical_model: value.canonical_model.to_owned(),
            provider: value.provider,
            input_per_million: value.input_per_million,
            cache_read_per_million: value.cache_read_per_million,
            cache_write_per_million: value.cache_write_per_million,
            cache_write_1h_per_million: value.cache_write_1h_per_million,
            output_per_million: value.output_per_million,
            reasoning_per_million: value.reasoning_per_million,
            context_tiers: Vec::new(),
        }
    }
}

impl CatalogModelPricing {
    /// Estimate USD cost breakdown for normalized non-overlapping token counts, applying
    /// the highest matching prompt-size context tier when `total_input_tokens > threshold`.
    pub fn estimate_tokens(&self, tokens: &TokenCounts) -> Option<CostBreakdown> {
        let prompt_tokens = tokens.total_input_tokens();
        let active_tier = self
            .context_tiers
            .iter()
            .find(|tier| prompt_tokens > tier.threshold_tokens);

        let (
            input_rate,
            cache_read_rate,
            cache_write_rate,
            cache_write_1h_rate,
            output_rate,
            reasoning_rate,
        ) = match active_tier {
            Some(tier) => (
                tier.input_per_million,
                tier.cache_read_per_million,
                tier.cache_write_per_million,
                tier.cache_write_1h_per_million,
                tier.output_per_million,
                tier.reasoning_per_million,
            ),
            None => (
                self.input_per_million,
                self.cache_read_per_million,
                self.cache_write_per_million,
                self.cache_write_1h_per_million,
                self.output_per_million,
                self.reasoning_per_million,
            ),
        };

        let input_usd = tokens_to_usd(tokens.input_tokens, input_rate)?;
        let cache_read_usd = tokens_to_usd(tokens.cache_read_tokens, cache_read_rate)?;

        let w1h_raw = tokens.cache_write_1h_tokens.unwrap_or(0);
        let w1h = w1h_raw.min(tokens.cache_write_tokens);
        let standard_write_tokens = tokens.cache_write_tokens.saturating_sub(w1h);
        let rate_1h = cache_write_1h_rate.unwrap_or(cache_write_rate);

        let cache_write_5m_usd = tokens_to_usd(standard_write_tokens, cache_write_rate)?;
        let cache_write_1h_usd = tokens_to_usd(w1h, rate_1h)?;
        let cache_write_usd = cache_write_5m_usd + cache_write_1h_usd;
        if !cache_write_usd.is_finite() || cache_write_usd < 0.0 {
            return None;
        }

        let output_usd = tokens_to_usd(tokens.output_tokens, output_rate)?;
        let reasoning_usd = tokens_to_usd(tokens.reasoning_tokens, reasoning_rate)?;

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

    fn is_valid(&self) -> bool {
        let rates_ok = [
            self.input_per_million,
            self.cache_read_per_million,
            self.cache_write_per_million,
            self.output_per_million,
            self.reasoning_per_million,
        ]
        .into_iter()
        .all(|v| v.is_finite() && v >= 0.0)
            && self
                .cache_write_1h_per_million
                .is_none_or(|v| v.is_finite() && v >= 0.0);

        rates_ok
            && self.context_tiers.iter().all(|tier| {
                [
                    tier.input_per_million,
                    tier.cache_read_per_million,
                    tier.cache_write_per_million,
                    tier.output_per_million,
                    tier.reasoning_per_million,
                ]
                .into_iter()
                .all(|v| v.is_finite() && v >= 0.0)
                    && tier
                        .cache_write_1h_per_million
                        .is_none_or(|v| v.is_finite() && v >= 0.0)
            })
    }
}

/// Persisted on-disk LiteLLM pricing cache (`<data_dir>/usage-pricing-cache.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PricingCacheFile {
    pub version: u32,
    #[serde(with = "super::types::rfc3339")]
    pub fetched_at: DateTime<Utc>,
    pub source_url: String,
    #[serde(default)]
    pub entries: BTreeMap<String, CatalogModelPricing>,
}

impl PricingCacheFile {
    /// True when the cache entry is within `ttl` relative to `now`.
    pub fn is_fresh(&self, now: DateTime<Utc>, ttl: Duration) -> bool {
        is_timestamp_fresh(self.fetched_at, now, ttl)
    }

    /// Load a pricing cache file from `path`, returning `None` if missing, corrupt,
    /// or incompatible schema version.
    pub fn load(path: &Path) -> Option<Self> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
            Err(err) => {
                tracing::debug!(error = %err, "failed to read usage pricing cache; falling back to pinned defaults");
                return None;
            }
        };
        let mut cache: Self = match serde_json::from_slice(&bytes) {
            Ok(cache) => cache,
            Err(err) => {
                tracing::debug!(error = %err, "corrupt usage pricing cache JSON; falling back to pinned defaults");
                return None;
            }
        };
        if cache.version != PRICING_CACHE_SCHEMA_VERSION {
            tracing::debug!(
                found_version = cache.version,
                expected_version = PRICING_CACHE_SCHEMA_VERSION,
                "usage pricing cache schema mismatch; ignoring"
            );
            return None;
        }
        cache
            .entries
            .retain(|k, v| !k.trim().is_empty() && v.is_valid());
        for entry in cache.entries.values_mut() {
            entry
                .context_tiers
                .sort_by_key(|tier| std::cmp::Reverse(tier.threshold_tokens));
        }
        Some(cache)
    }

    /// Atomically persist the pricing cache to `path` with `0o600` permissions on Unix.
    pub fn save_atomic(&self, path: &Path) -> std::io::Result<()> {
        write_json_atomic(path, self, "usage-pricing-cache.json")
    }
}

/// Persisted per-host model price overrides (`<data_dir>/usage-pricing-overrides.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PricingOverridesFile {
    #[serde(default)]
    pub overrides: BTreeMap<String, ModelPriceOverride>,
}

impl PricingOverridesFile {
    /// Load overrides from `path`, accepting either `{ "overrides": { ... } }` or a
    /// bare `{ "<model>": { ... } }` map. Returns `None` on missing or corrupt files.
    pub fn load(path: &Path) -> Option<Self> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
            Err(err) => {
                tracing::debug!(error = %err, "failed to read usage pricing overrides file; ignoring");
                return None;
            }
        };
        let value: Value = match serde_json::from_slice(&bytes) {
            Ok(value) => value,
            Err(err) => {
                tracing::debug!(error = %err, "corrupt usage pricing overrides JSON; ignoring");
                return None;
            }
        };

        let raw_map: BTreeMap<String, ModelPriceOverride> = if value.get("overrides").is_some() {
            serde_json::from_value::<Self>(value).ok()?.overrides
        } else {
            serde_json::from_value::<BTreeMap<String, ModelPriceOverride>>(value).ok()?
        };

        let valid = raw_map
            .into_iter()
            .filter(|(k, v)| !k.trim().is_empty() && v.validate().is_ok())
            .collect();
        Some(Self { overrides: valid })
    }

    /// Atomically persist overrides to `path` with `0o600` permissions on Unix.
    pub fn save_atomic(&self, path: &Path) -> std::io::Result<()> {
        write_json_atomic(path, self, "usage-pricing-overrides.json")
    }
}

/// Abstraction for fetching remote LiteLLM pricing JSON (injectable in tests).
pub trait PricingFetcher: Send + Sync {
    fn fetch(&self, url: &str) -> Result<String, String>;
}

/// Default remote fetcher invoking `curl` with strict timeouts and size caps (zero extra Cargo deps).
#[derive(Debug, Default, Clone, Copy)]
pub struct CurlPricingFetcher;

impl PricingFetcher for CurlPricingFetcher {
    fn fetch(&self, url: &str) -> Result<String, String> {
        let trimmed = url.trim();
        if !trimmed.starts_with("https://") {
            return Err("pricing URL must start with https://".to_owned());
        }
        let curl = goat2_engine_api::vault_fence::program::unchangeable("curl");
        let mut curl = std::process::Command::new(curl.map_err(|error| error.to_string())?);
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut curl);
        curl.args([
            "-fsSL",
            "--connect-timeout",
            "3",
            "--max-time",
            "15",
            "--max-filesize",
            "16777216",
            "--",
            trimmed,
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
        // std output()'s stdio, spawned under the host's spawn lock (goat2_engine_api::spawn_guard);
        // the wait runs outside it.
        let output = goat2_engine_api::spawn_guard::spawn_locked(|| curl.spawn())
            .and_then(std::process::Child::wait_with_output)
            .map_err(|err| format!("failed to invoke curl: {err}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "curl exited with {}: {}",
                output.status,
                stderr.trim()
            ));
        }
        String::from_utf8(output.stdout)
            .map_err(|err| format!("remote pricing catalog is not valid UTF-8: {err}"))
    }
}

/// Diagnostic summary of the active pricing catalog layers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PricingCatalogStatus {
    pub pinned_models: usize,
    pub cached_models: usize,
    pub override_models: usize,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "super::types::rfc3339_opt"
    )]
    pub cache_fetched_at: Option<DateTime<Utc>>,
    pub cache_stale: bool,
}

/// Layered model pricing catalog combining per-host overrides, cached/refreshed LiteLLM
/// entries, and pinned offline defaults.
#[derive(Debug, Clone)]
pub struct PricingCatalog {
    overrides: BTreeMap<String, CatalogModelPricing>,
    cached: BTreeMap<String, CatalogModelPricing>,
    cache_fetched_at: Option<DateTime<Utc>>,
    cache_ttl: Duration,
}

impl Default for PricingCatalog {
    fn default() -> Self {
        Self::default_offline()
    }
}

impl PricingCatalog {
    /// Create a catalog backed solely by the pinned offline pricing table.
    pub fn default_offline() -> Self {
        Self {
            overrides: BTreeMap::new(),
            cached: BTreeMap::new(),
            cache_fetched_at: None,
            cache_ttl: DEFAULT_PRICING_CACHE_TTL,
        }
    }

    /// Load a pricing catalog from `config` (pinned defaults + optional disk cache +
    /// optional disk/config overrides). Missing or corrupt files never fail and fall
    /// back cleanly to the pinned offline table.
    pub fn load(config: &UsageLedgerConfig) -> Self {
        let mut catalog = Self {
            overrides: BTreeMap::new(),
            cached: BTreeMap::new(),
            cache_fetched_at: None,
            cache_ttl: config.pricing_cache_ttl,
        };

        if let Some(cache_path) = config.pricing_cache_path.as_deref()
            && let Some(cache) = PricingCacheFile::load(cache_path)
        {
            catalog.cached = cache.entries;
            catalog.cache_fetched_at = Some(cache.fetched_at);
        }

        let mut merged_overrides = BTreeMap::new();
        if let Some(overrides_path) = config.pricing_overrides_path.as_deref()
            && let Some(file) = PricingOverridesFile::load(overrides_path)
        {
            merged_overrides.extend(file.overrides);
        }
        for (model, ov) in &config.pricing_overrides {
            if !model.trim().is_empty() && ov.validate().is_ok() {
                merged_overrides.insert(model.clone(), ov.clone());
            }
        }
        let _ = catalog.set_overrides(merged_overrides);

        catalog
    }

    /// Validate and replace all per-host model price overrides in memory.
    pub fn set_overrides(
        &mut self,
        overrides: BTreeMap<String, ModelPriceOverride>,
    ) -> Result<(), String> {
        let mut compiled = BTreeMap::new();
        for (raw_model, ov) in overrides {
            let trimmed = raw_model.trim();
            if trimmed.is_empty() {
                return Err("pricing override model name cannot be empty".to_owned());
            }
            ov.validate()?;

            let exact_lower = trimmed.to_ascii_lowercase();
            let normalized = normalize_model_slug(&exact_lower);
            let canonical = if normalized.is_empty() {
                exact_lower.clone()
            } else {
                normalized.clone()
            };
            let entry = ov.to_catalog_pricing(canonical.clone());
            if exact_lower != canonical && exact_lower.contains('/') {
                compiled.insert(exact_lower, entry.clone());
            }
            compiled.insert(canonical, entry);
        }
        self.overrides = compiled;
        Ok(())
    }

    /// Fetch, parse, and install a LiteLLM pricing catalog from `url`, atomically persisting
    /// to `cache_path` when supplied. Returns the number of parsed catalog entries.
    pub fn refresh_remote(
        &mut self,
        url: &str,
        fetcher: &dyn PricingFetcher,
        cache_path: Option<&Path>,
    ) -> Result<usize, String> {
        let body = fetcher.fetch(url)?;
        let parsed = parse_litellm_catalog(&body)?;
        self.install_remote_entries(url, parsed, cache_path)
    }

    /// Install a pre-fetched, parsed LiteLLM pricing catalog and atomically persist it to
    /// `cache_path` when supplied. Allows callers to perform network I/O outside any mutex.
    pub fn install_remote_entries(
        &mut self,
        url: &str,
        parsed: BTreeMap<String, CatalogModelPricing>,
        cache_path: Option<&Path>,
    ) -> Result<usize, String> {
        if parsed.is_empty() {
            return Err(
                "remote LiteLLM pricing catalog contained no valid model entries".to_owned(),
            );
        }
        let now = Utc::now();
        if let Some(path) = cache_path {
            let file = PricingCacheFile {
                version: PRICING_CACHE_SCHEMA_VERSION,
                fetched_at: now,
                source_url: url.to_owned(),
                entries: parsed.clone(),
            };
            file.save_atomic(path)
                .map_err(|err| format!("failed to persist pricing cache: {err}"))?;
        }
        let count = parsed.len();
        self.cached = parsed;
        self.cache_fetched_at = Some(now);
        Ok(count)
    }

    /// Deterministic hash of the active pricing overrides and cached LiteLLM catalog so SQLite
    /// materialized rollups automatically re-price whenever overrides or remote prices change.
    pub(crate) fn fingerprint(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(b"pricing-fp-v1:");
        if let Ok(bytes) = serde_json::to_vec(&self.overrides) {
            hasher.update((bytes.len() as u64).to_le_bytes());
            hasher.update(&bytes);
        }
        if let Ok(bytes) = serde_json::to_vec(&self.cached) {
            hasher.update((bytes.len() as u64).to_le_bytes());
            hasher.update(&bytes);
        }
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(16);
        for byte in &digest[..8] {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        hex
    }

    /// Look up model pricing across layers:
    /// **per-host overrides > cached/refreshed LiteLLM catalog > pinned offline default**.
    pub fn lookup(&self, model: &str) -> Option<CatalogModelPricing> {
        let exact_lower = model.trim().to_ascii_lowercase();
        if exact_lower.is_empty() {
            return None;
        }
        let normalized = normalize_model_slug(&exact_lower);
        let agy_rate = super::antigravity_proto::antigravity_rate_model(&normalized);

        if let Some(found) = lookup_in_map(&self.overrides, &exact_lower, &normalized) {
            return Some(found.clone());
        }
        if agy_rate != normalized
            && let Some(found) = lookup_in_map(&self.overrides, &agy_rate, &agy_rate)
        {
            return Some(found.clone());
        }
        if let Some(found) = lookup_in_map(&self.cached, &exact_lower, &normalized) {
            return Some(found.clone());
        }
        if agy_rate != normalized
            && let Some(found) = lookup_in_map(&self.cached, &agy_rate, &agy_rate)
        {
            return Some(found.clone());
        }
        lookup_pricing(model).map(CatalogModelPricing::from)
    }

    /// Estimate USD cost breakdown using this catalog.
    pub fn estimate_cost(&self, model: &str, tokens: &TokenCounts) -> Option<CostBreakdown> {
        let pricing = self.lookup(model)?;
        pricing.estimate_tokens(tokens)
    }

    /// Compute combined estimated, reported, and effective USD costs using this catalog.
    pub fn calculate_cost(
        &self,
        model: &str,
        tokens: &TokenCounts,
        reported_cost_usd: Option<f64>,
    ) -> CostCalculation {
        let reported_usd = sanitize_reported_cost(reported_cost_usd);
        let breakdown = self.estimate_cost(model, tokens);
        let estimated_usd = breakdown.map(|b| b.total_usd);
        let effective_usd = reported_usd.or(estimated_usd);
        CostCalculation {
            estimated_usd,
            reported_usd,
            effective_usd,
            breakdown,
        }
    }

    /// Return current diagnostic status of all pricing layers relative to `Utc::now()`.
    pub fn status(&self) -> PricingCatalogStatus {
        self.status_at(Utc::now())
    }

    /// Return diagnostic status of all pricing layers relative to `now`.
    pub fn status_at(&self, now: DateTime<Utc>) -> PricingCatalogStatus {
        let cache_stale = self
            .cache_fetched_at
            .is_none_or(|ts| !is_timestamp_fresh(ts, now, self.cache_ttl));
        PricingCatalogStatus {
            pinned_models: pinned_model_pricing().len(),
            cached_models: self.cached.len(),
            override_models: self.overrides.len(),
            cache_fetched_at: self.cache_fetched_at,
            cache_stale,
        }
    }
}

/// Estimate USD cost breakdown for `model` and `tokens` using `catalog`.
pub fn estimate_cost_with_catalog(
    catalog: &PricingCatalog,
    model: &str,
    tokens: &TokenCounts,
) -> Option<CostBreakdown> {
    catalog.estimate_cost(model, tokens)
}

/// Compute combined estimated, reported, and effective USD costs using `catalog`.
pub fn calculate_cost_with_catalog(
    catalog: &PricingCatalog,
    model: &str,
    tokens: &TokenCounts,
    reported_cost_usd: Option<f64>,
) -> CostCalculation {
    catalog.calculate_cost(model, tokens, reported_cost_usd)
}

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

fn infer_provider(key: &str, litellm_provider: Option<&str>) -> UsageProvider {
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

fn lookup_in_map<'a>(
    map: &'a BTreeMap<String, CatalogModelPricing>,
    exact_lower: &str,
    normalized: &str,
) -> Option<&'a CatalogModelPricing> {
    if map.is_empty() {
        return None;
    }

    // 1. Exact lowercased match (preserves explicit provider-prefixed keys like `opencode_go/model`).
    if let Some(found) = map.get(exact_lower) {
        return Some(found);
    }

    if normalized.is_empty() {
        return None;
    }

    // 2. Exact normalized slug match (and canonical display-name aliases such as "Orchestrator").
    if let Some(found) = map.get(normalized) {
        return Some(found);
    }
    if let Some(alias) = canonical_display_alias(normalized)
        && let Some(found) = map.get(alias)
    {
        return Some(found);
    }

    // 3. Claude dot-version normalization (e.g. `claude-sonnet-4.6` -> `claude-sonnet-4-6`).
    let claude_dashed = normalize_claude_version_dots(normalized);
    if let Some(dashed) = claude_dashed.as_deref()
        && let Some(found) = map.get(dashed)
    {
        return Some(found);
    }

    // 4. Date-suffix stripped exact match.
    let stripped = strip_date_suffix(normalized);
    if stripped != normalized
        && let Some(found) = map.get(stripped)
    {
        return Some(found);
    }

    if let Some(dashed) = claude_dashed.as_deref() {
        let dashed_stripped = strip_date_suffix(dashed);
        if dashed_stripped != dashed
            && let Some(found) = map.get(dashed_stripped)
        {
            return Some(found);
        }
    }

    // 5. Boundary-aligned safe longest prefix match.
    if let Some(dashed) = claude_dashed.as_deref()
        && let Some(found) = lookup_longest_prefix_in_map(map, dashed)
    {
        return Some(found);
    }

    lookup_longest_prefix_in_map(map, normalized)
}

fn lookup_longest_prefix_in_map<'a>(
    map: &'a BTreeMap<String, CatalogModelPricing>,
    slug: &str,
) -> Option<&'a CatalogModelPricing> {
    let mut best: Option<(&str, &'a CatalogModelPricing)> = None;
    for (key, entry) in map {
        if let Some(rest) = slug.strip_prefix(key.as_str())
            && is_safe_prefix_suffix(rest)
            && best.is_none_or(|(prev_key, _)| key.len() > prev_key.len())
        {
            best = Some((key.as_str(), entry));
        }
    }
    best.map(|(_, entry)| entry)
}

fn is_timestamp_fresh(fetched_at: DateTime<Utc>, now: DateTime<Utc>, ttl: Duration) -> bool {
    if ttl.is_zero() {
        return false;
    }
    let Ok(ttl_chrono) = chrono::Duration::from_std(ttl) else {
        return true;
    };
    now.signed_duration_since(fetched_at) <= ttl_chrono
}

fn write_json_atomic<T: Serialize>(
    path: &Path,
    value: &T,
    fallback_file_name: &str,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }

    let body = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(fallback_file_name);
    let tmp_name = format!("{file_name}.tmp.{}", Uuid::new_v4());
    let tmp_path = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    };

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let write_result = (|| -> std::io::Result<()> {
        let mut file = options.open(&tmp_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(&body)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Ok(dir) = File::open(parent)
    {
        let _ = dir.sync_all();
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockFetcher(Result<String, String>);

    impl PricingFetcher for MockFetcher {
        fn fetch(&self, _url: &str) -> Result<String, String> {
            self.0.clone()
        }
    }

    fn assert_approx(actual: f64, expected: f64) {
        let diff = (actual - expected).abs();
        assert!(
            diff < 1e-9,
            "expected {expected}, got {actual} (diff {diff})"
        );
    }

    #[test]
    fn parse_litellm_catalog_handles_cache_rates_context_tiers_and_skips_malformed() {
        let payload = r#"{
            "sample_spec": { "input_cost_per_token": 0.0, "output_cost_per_token": 0.0 },
            "anthropic/claude-sonnet-4-6": {
                "litellm_provider": "anthropic",
                "input_cost_per_token": 0.000003,
                "output_cost_per_token": 0.000015,
                "cache_read_input_token_cost": 0.0000003,
                "cache_creation_input_token_cost": 0.00000375,
                "cache_creation_input_token_cost_above_1hr": 0.000006,
                "input_cost_per_token_above_200k_tokens": 0.000006,
                "output_cost_per_token_above_200k_tokens": 0.0000225,
                "cache_read_input_token_cost_above_200k_tokens": 0.0000006,
                "cache_creation_input_token_cost_above_200k_tokens": 0.0000075
            },
            "bedrock/anthropic.claude-sonnet-4-6-v1:0": {
                "litellm_provider": "bedrock",
                "input_cost_per_token": 0.000009,
                "output_cost_per_token": 0.000045
            },
            "bad-negative": {
                "input_cost_per_token": -0.000001,
                "output_cost_per_token": 0.000002
            },
            "missing-output": {
                "input_cost_per_token": 0.000001
            }
        }"#;

        let parsed = parse_litellm_catalog(payload).expect("valid LiteLLM JSON");
        assert!(!parsed.contains_key("sample_spec"));
        assert!(!parsed.contains_key("bad-negative"));
        assert!(!parsed.contains_key("missing-output"));

        // First-party Anthropic rate wins over Bedrock reseller for the bare slug.
        let sonnet = parsed.get("claude-sonnet-4-6").expect("bare alias present");
        assert_approx(sonnet.input_per_million, 3.0);
        assert_approx(sonnet.output_per_million, 15.0);
        assert_approx(sonnet.cache_read_per_million, 0.3);
        assert_approx(sonnet.cache_write_per_million, 3.75);
        assert_approx(sonnet.cache_write_1h_per_million.unwrap(), 6.0);
        assert_eq!(sonnet.context_tiers.len(), 1);
        assert_eq!(sonnet.context_tiers[0].threshold_tokens, 200_000);
        assert_approx(sonnet.context_tiers[0].input_per_million, 6.0);
        assert_approx(sonnet.context_tiers[0].output_per_million, 22.5);

        // Context tier triggers when total_input_tokens > 200_000.
        let under = TokenCounts {
            input_tokens: 150_000,
            cache_read_tokens: 50_000,
            output_tokens: 100_000,
            ..Default::default()
        };
        let over = TokenCounts {
            input_tokens: 200_001,
            output_tokens: 100_000,
            ..Default::default()
        };
        // Under (200k exact): base tier => 0.15*3 + 0.05*0.3 + 0.1*15 = 0.45 + 0.015 + 1.5 = 1.965
        assert_approx(sonnet.estimate_tokens(&under).unwrap().total_usd, 1.965);
        // Over (200,001): >200k tier => 0.200001*6 + 0.1*22.5 = 1.200006 + 2.25 = 3.450006
        assert_approx(sonnet.estimate_tokens(&over).unwrap().total_usd, 3.450006);
    }

    #[test]
    fn precedence_overrides_beat_remote_cache_which_beats_pinned_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let cache_path = tmp.path().join("usage-pricing-cache.json");

        let mut catalog = PricingCatalog::default_offline();
        // Pinned gpt-5.4 is $2.50/M input.
        assert_approx(catalog.lookup("gpt-5.4").unwrap().input_per_million, 2.50);
        assert!(catalog.lookup("custom-litellm-model").is_none());

        let fetcher = MockFetcher(Ok(r#"{
            "gpt-5.4": { "input_cost_per_token": 0.000004, "output_cost_per_token": 0.000020 },
            "custom-litellm-model": { "input_cost_per_token": 0.000001, "output_cost_per_token": 0.000005 }
        }"#
        .to_owned()));
        let count = catalog
            .refresh_remote(
                "https://example.invalid/prices.json",
                &fetcher,
                Some(&cache_path),
            )
            .expect("refresh succeeds");
        assert_eq!(count, 2);
        assert!(cache_path.exists());
        assert_approx(catalog.lookup("gpt-5.4").unwrap().input_per_million, 4.0);
        assert_approx(
            catalog
                .lookup("custom-litellm-model")
                .unwrap()
                .input_per_million,
            1.0,
        );

        // Per-host override beats remote cache AND pinned defaults.
        let mut overrides = BTreeMap::new();
        overrides.insert(
            "gpt-5.4".to_owned(),
            ModelPriceOverride {
                input_per_million: 9.5,
                output_per_million: 30.0,
                cache_read_per_million: Some(1.0),
                cache_write_per_million: None,
                cache_write_1h_per_million: None,
                reasoning_per_million: None,
            },
        );
        catalog.set_overrides(overrides).expect("valid override");
        assert_approx(catalog.lookup("gpt-5.4").unwrap().input_per_million, 9.5);
        assert_approx(
            catalog.lookup("gpt-5.4").unwrap().cache_read_per_million,
            1.0,
        );
        // Unoverridden model still resolves from remote cache.
        assert_approx(
            catalog
                .lookup("custom-litellm-model")
                .unwrap()
                .input_per_million,
            1.0,
        );
        // Pinned-only model still resolves from pinned defaults.
        assert_approx(catalog.lookup("o3-mini").unwrap().input_per_million, 1.10);
    }

    #[test]
    fn invalid_overrides_are_rejected_without_mutating_catalog() {
        let mut catalog = PricingCatalog::default_offline();
        for bad in [-1.0, f64::NAN, f64::INFINITY] {
            let mut map = BTreeMap::new();
            map.insert(
                "gpt-5.4".to_owned(),
                ModelPriceOverride {
                    input_per_million: bad,
                    output_per_million: 10.0,
                    cache_read_per_million: None,
                    cache_write_per_million: None,
                    cache_write_1h_per_million: None,
                    reasoning_per_million: None,
                },
            );
            assert!(catalog.set_overrides(map).is_err());
        }
        assert_eq!(catalog.status().override_models, 0);
    }
}
