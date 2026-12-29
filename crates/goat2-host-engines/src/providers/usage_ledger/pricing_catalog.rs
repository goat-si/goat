//! LiteLLM-compatible pricing catalog with pinned offline defaults, optional atomic
//! remote refresh cache, and per-host model price overrides.
//!
//! Resolution precedence:
//! 1. Per-host overrides (`<data_dir>/usage-pricing-overrides.json` / config overrides)
//! 2. Cached / refreshed LiteLLM catalog (`<data_dir>/usage-pricing-cache.json`)
//! 3. Pinned offline default table (`pricing::MODEL_PRICING`)

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[path = "pricing_catalog_litellm.rs"]
mod litellm;

use litellm::infer_provider;
pub use litellm::parse_litellm_catalog;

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

    /// Deterministic hash of the active pricing overrides, cached LiteLLM catalog, and pinned
    /// offline table so SQLite materialized rollups automatically re-price whenever overrides,
    /// remote prices, or pinned defaults change.
    pub(crate) fn fingerprint(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(b"pricing-fp-v2:");
        if let Ok(bytes) = serde_json::to_vec(&self.overrides) {
            hasher.update((bytes.len() as u64).to_le_bytes());
            hasher.update(&bytes);
        }
        if let Ok(bytes) = serde_json::to_vec(&self.cached) {
            hasher.update((bytes.len() as u64).to_le_bytes());
            hasher.update(&bytes);
        }
        if let Ok(bytes) = serde_json::to_vec(pinned_model_pricing()) {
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
    if let Some(dashed) = claude_dashed.as_deref() {
        if let Some(found) = map.get(dashed) {
            return Some(found);
        }
        if let Some(alias) = canonical_display_alias(dashed)
            && let Some(found) = map.get(alias)
        {
            return Some(found);
        }
    }

    // 4. Date-suffix stripped exact match.
    let stripped = strip_date_suffix(normalized);
    if stripped != normalized {
        if let Some(found) = map.get(stripped) {
            return Some(found);
        }
        if let Some(alias) = canonical_display_alias(stripped)
            && let Some(found) = map.get(alias)
        {
            return Some(found);
        }
    }

    if let Some(dashed) = claude_dashed.as_deref() {
        let dashed_stripped = strip_date_suffix(dashed);
        if dashed_stripped != dashed {
            if let Some(found) = map.get(dashed_stripped) {
                return Some(found);
            }
            if let Some(alias) = canonical_display_alias(dashed_stripped)
                && let Some(found) = map.get(alias)
            {
                return Some(found);
            }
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
#[path = "pricing_catalog_tests.rs"]
mod tests;
