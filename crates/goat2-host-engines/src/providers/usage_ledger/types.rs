//! Core domain types for the host-internal Usage Ledger.
//!
//! All token counts use a normalized, non-overlapping breakdown so totals and cost
//! calculations remain strictly additive across providers:
//!
//! - `input_tokens`: non-cached (fresh) input tokens
//! - `cache_read_tokens`: input tokens served from prompt cache
//! - `cache_write_tokens`: input tokens written to prompt cache
//! - `cache_write_5m_tokens` / `cache_write_1h_tokens`: optional TTL sub-breakdown of
//!   `cache_write_tokens` for tiered cache-write pricing
//! - `output_tokens`: non-reasoning output tokens
//! - `reasoning_tokens`: reasoning/thinking output tokens
//! - `total_tokens`: `input_tokens + cache_read_tokens + cache_write_tokens + output_tokens + reasoning_tokens`

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::pricing_catalog::{
    DEFAULT_LITELLM_PRICING_URL, DEFAULT_PRICING_CACHE_TTL, ModelPriceOverride,
};

pub mod rfc3339 {
    use super::*;

    pub fn serialize<S: Serializer>(dt: &DateTime<Utc>, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&dt.to_rfc3339())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<DateTime<Utc>, D::Error> {
        let raw = String::deserialize(deserializer)?;
        DateTime::parse_from_rfc3339(&raw)
            .map(|dt| dt.with_timezone(&Utc))
            .map_err(serde::de::Error::custom)
    }
}

pub mod rfc3339_opt {
    use super::*;

    pub fn serialize<S: Serializer>(
        dt: &Option<DateTime<Utc>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match dt {
            Some(value) => serializer.serialize_some(&value.to_rfc3339()),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<DateTime<Utc>>, D::Error> {
        let opt = Option::<String>::deserialize(deserializer)?;
        opt.map(|raw| {
            DateTime::parse_from_rfc3339(&raw)
                .map(|dt| dt.with_timezone(&Utc))
                .map_err(serde::de::Error::custom)
        })
        .transpose()
    }
}

/// Provider family associated with a usage event or log source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UsageProvider {
    Codex,
    Claude,
    Gemini,
    Antigravity,
    #[serde(rename = "opencode", alias = "openCode")]
    OpenCode,
    Cursor,
    Grok,
    /// Pi coding agent session history (v1 packages/provider-pi/src/server/usage.ts @ 916b5ccc1b2).
    Pi,
    /// OMO (Pi's branded build) session history, same format as Pi.
    Omo,
    Other,
}

impl UsageProvider {
    /// Canonical lowercase identifier string used in grouped reports.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Gemini => "gemini",
            Self::Antigravity => "antigravity",
            Self::OpenCode => "opencode",
            Self::Cursor => "cursor",
            Self::Grok => "grok",
            Self::Pi => "pi",
            Self::Omo => "omo",
            Self::Other => "other",
        }
    }
}

/// Non-overlapping token counts for a single event or an aggregated total.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenCounts {
    /// Fresh (non-cached) input tokens.
    pub input_tokens: u64,
    /// Input tokens served from cache.
    pub cache_read_tokens: u64,
    /// Input tokens written into cache.
    pub cache_write_tokens: u64,
    /// Optional 5-minute ephemeral cache-write subset of `cache_write_tokens`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_5m_tokens: Option<u64>,
    /// Optional 1-hour ephemeral cache-write subset of `cache_write_tokens`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_1h_tokens: Option<u64>,
    /// Non-reasoning output tokens.
    pub output_tokens: u64,
    /// Reasoning / thinking output tokens.
    pub reasoning_tokens: u64,
}

impl TokenCounts {
    /// Total input tokens across fresh, cache-read, and cache-write buckets.
    pub fn total_input_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
    }

    /// Total output tokens across visible output and reasoning tokens.
    pub fn total_output_tokens(&self) -> u64 {
        self.output_tokens.saturating_add(self.reasoning_tokens)
    }

    /// Total tokens across all non-overlapping buckets.
    pub fn total_tokens(&self) -> u64 {
        self.total_input_tokens()
            .saturating_add(self.total_output_tokens())
    }

    /// True when every token bucket is zero.
    pub fn is_zero(&self) -> bool {
        self.input_tokens == 0
            && self.cache_read_tokens == 0
            && self.cache_write_tokens == 0
            && self.output_tokens == 0
            && self.reasoning_tokens == 0
    }

    /// Fraction of input tokens served from cache, in `[0.0, 1.0]`.
    pub fn cache_hit_rate(&self) -> f64 {
        let total_input = self.total_input_tokens();
        if total_input == 0 {
            0.0
        } else {
            (self.cache_read_tokens as f64 / total_input as f64).clamp(0.0, 1.0)
        }
    }

    /// Add another `TokenCounts` into `self` using saturating arithmetic.
    pub fn add_assign(&mut self, other: &Self) {
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(other.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(other.cache_write_tokens);
        if other.cache_write_5m_tokens.is_some() || self.cache_write_5m_tokens.is_some() {
            self.cache_write_5m_tokens = Some(
                self.cache_write_5m_tokens
                    .unwrap_or(0)
                    .saturating_add(other.cache_write_5m_tokens.unwrap_or(0)),
            );
        }
        if other.cache_write_1h_tokens.is_some() || self.cache_write_1h_tokens.is_some() {
            self.cache_write_1h_tokens = Some(
                self.cache_write_1h_tokens
                    .unwrap_or(0)
                    .saturating_add(other.cache_write_1h_tokens.unwrap_or(0)),
            );
        }
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(other.reasoning_tokens);
    }

    /// Merge another `TokenCounts` into `self` using component-wise maximums
    /// (used when collapsing duplicate streaming chunks or resumed transcript copies).
    pub fn merge_max(&mut self, other: &Self) {
        self.input_tokens = self.input_tokens.max(other.input_tokens);
        self.cache_read_tokens = self.cache_read_tokens.max(other.cache_read_tokens);
        self.cache_write_tokens = self.cache_write_tokens.max(other.cache_write_tokens);
        self.cache_write_5m_tokens = match (self.cache_write_5m_tokens, other.cache_write_5m_tokens)
        {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        };
        self.cache_write_1h_tokens = match (self.cache_write_1h_tokens, other.cache_write_1h_tokens)
        {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        };
        self.output_tokens = self.output_tokens.max(other.output_tokens);
        self.reasoning_tokens = self.reasoning_tokens.max(other.reasoning_tokens);
    }
}

/// A single normalized usage record parsed from a CLI session log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageEvent {
    /// Provider log source (`codex`, `claude`, etc.).
    pub provider: UsageProvider,
    /// Model slug as observed in the log (or `"unknown"` when absent).
    pub model: String,
    /// Session or thread identifier extracted from the log or file name.
    pub session_id: String,
    /// Optional stable deduplication key (e.g. Claude `message.id` + `requestId`) used
    /// to collapse streaming updates in-place and prevent double-counting across resumed
    /// or forked session transcripts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedup_key: Option<String>,
    /// Event timestamp in UTC, when present or derivable.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "rfc3339_opt")]
    pub timestamp: Option<DateTime<Utc>>,
    /// Non-overlapping token counts for this event.
    pub tokens: TokenCounts,
    /// Cost explicitly reported by the CLI log in USD, when present and valid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_cost_usd: Option<f64>,
}

impl UsageEvent {
    /// Merge a newer or duplicated observation of the same logical message into `self`
    /// using per-field token maximums.
    pub fn merge_duplicate(&mut self, other: &Self) {
        self.tokens.merge_max(&other.tokens);
        if self.model == "unknown" && other.model != "unknown" {
            self.model = other.model.clone();
        }
        self.timestamp = match (self.timestamp, other.timestamp) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        };
        self.reported_cost_usd = match (self.reported_cost_usd, other.reported_cost_usd) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        };
    }
}

/// Time aggregation bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UsageWindow {
    /// Current UTC calendar day (`00:00:00Z` onward).
    Today,
    /// Rolling last 7 days (`now - 7 days` onward).
    Week7d,
    /// Rolling last 30 days (`now - 30 days` onward).
    Month30d,
    /// Rolling last 90 days (`now - 90 days` onward).
    Quarter90d,
    /// All recorded events regardless of timestamp.
    All,
}

/// Aggregated token and USD cost totals for a window or group.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageAggregate {
    pub event_count: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
    pub cache_hit_rate: f64,
    /// Sum of pricing-table estimated USD costs across priced events.
    pub estimated_cost_usd: f64,
    /// Sum of log-reported USD costs when at least one event reported a cost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_cost_usd: Option<f64>,
    /// Best-available USD cost: sums `reported_cost_usd.or(estimated_cost_usd)` per event.
    pub effective_cost_usd: f64,
    /// Number of events that had either a reported cost or a known model price.
    pub priced_event_count: u64,
    /// Number of events with neither a reported cost nor a known model price.
    pub unpriced_event_count: u64,
}

/// Usage aggregated for a single provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsageRow {
    pub provider: UsageProvider,
    pub aggregate: UsageAggregate,
}

/// Usage aggregated for a single `(provider, model)` pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelUsageRow {
    pub provider: UsageProvider,
    pub model: String,
    pub aggregate: UsageAggregate,
}

/// Usage aggregated for a single `(day, provider)` pair (`day` formatted `YYYY-MM-DD`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyUsageRow {
    pub day: String,
    pub provider: UsageProvider,
    pub aggregate: UsageAggregate,
}

/// Usage aggregated for a single `(provider, session_id)` pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionUsageRow {
    pub provider: UsageProvider,
    pub session_id: String,
    /// Distinct models observed in this session within the window, sorted.
    pub models: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "rfc3339_opt")]
    pub first_seen: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "rfc3339_opt")]
    pub last_seen: Option<DateTime<Utc>>,
    pub aggregate: UsageAggregate,
}

/// Complete grouped report for one time window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageBucketReport {
    pub window: UsageWindow,
    pub totals: UsageAggregate,
    pub by_provider: Vec<ProviderUsageRow>,
    pub by_model: Vec<ModelUsageRow>,
    pub by_day: Vec<DailyUsageRow>,
    pub by_session: Vec<SessionUsageRow>,
}

/// Multi-window snapshot produced by the Usage Ledger.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageLedgerSnapshot {
    #[serde(with = "rfc3339")]
    pub generated_at: DateTime<Utc>,
    pub today: UsageBucketReport,
    pub week_7d: UsageBucketReport,
    pub month_30d: UsageBucketReport,
    #[serde(rename = "quarter90d")]
    pub quarter_90d: UsageBucketReport,
    pub all: UsageBucketReport,
}

/// Diagnostic counters returned by an incremental scan pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanStats {
    pub files_discovered: usize,
    pub files_scanned: usize,
    pub files_skipped_unchanged: usize,
    pub files_reset_rotated: usize,
    pub files_pruned: usize,
    pub bytes_read: u64,
    pub events_added: usize,
    pub malformed_lines_skipped: usize,
    pub oversized_lines_skipped: usize,
    pub partial_trailing_files: usize,
}

/// Configuration for [`crate::providers::usage_ledger::UsageLedger`].
#[derive(Debug, Clone)]
pub struct UsageLedgerConfig {
    /// Root directory containing provider log directories (`.codex`, `.claude`, `.gemini`, etc.).
    pub home_dir: PathBuf,
    /// Optional host data directory (used for per-instance provider profiles such as
    /// `<data_dir>/providers/antigravity/**/conversations/*.db`).
    pub data_dir: Option<PathBuf>,
    /// Optional explicit Codex sessions root (defaults to `<home_dir>/.codex/sessions`).
    pub codex_sessions_dir: Option<PathBuf>,
    /// Optional explicit Claude projects root (defaults to `<home_dir>/.claude/projects`).
    pub claude_projects_dir: Option<PathBuf>,
    /// Optional explicit Gemini CLI root (defaults to `<home_dir>/.gemini`).
    pub gemini_logs_dir: Option<PathBuf>,
    /// Optional explicit Antigravity logs root (defaults to `<home_dir>/.antigravity`,
    /// `<home_dir>/.gemini/antigravity`, `<home_dir>/.gemini/antigravity-cli`, and
    /// `<data_dir>/providers/antigravity/**/conversations/*.db`).
    pub antigravity_logs_dir: Option<PathBuf>,
    /// Optional explicit OpenCode data directory (defaults to `<home_dir>/.local/share/opencode`).
    pub opencode_data_dir: Option<PathBuf>,
    /// Optional explicit Cursor logs root (defaults to `<home_dir>/.cursor`).
    pub cursor_logs_dir: Option<PathBuf>,
    /// Optional explicit Grok logs root (defaults to `<home_dir>/.grok`).
    pub grok_logs_dir: Option<PathBuf>,
    /// Optional explicit Pi sessions root (defaults to `<home_dir>/.pi/agent/sessions`; see [Self::with_env]).
    pub pi_sessions_dir: Option<PathBuf>,
    /// Optional explicit OMO sessions root (defaults to `<home_dir>/.omo/agent/sessions`; see [Self::with_env]).
    pub omo_sessions_dir: Option<PathBuf>,
    /// Optional path to persist cursor & incremental ledger cache
    /// (typically `<data_dir>/usage-ledger-cursor.json`). When `None`, runs in-memory only.
    pub cursor_path: Option<PathBuf>,
    /// Optional path to persist the cached LiteLLM pricing catalog
    /// (typically `<data_dir>/usage-pricing-cache.json`).
    pub pricing_cache_path: Option<PathBuf>,
    /// Optional path to persist per-host model price overrides
    /// (typically `<data_dir>/usage-pricing-overrides.json`).
    pub pricing_overrides_path: Option<PathBuf>,
    /// Upstream URL used when refreshing the LiteLLM pricing catalog.
    pub pricing_url: String,
    /// Freshness TTL for the on-disk LiteLLM pricing cache.
    pub pricing_cache_ttl: Duration,
    /// Whether `UsageLedgerService::start_background` automatically starts the periodic remote
    /// pricing refresh loop (disabled by default in `UsageLedgerConfig::new` so unit and
    /// integration tests never invoke external network tools unless opted in).
    pub pricing_auto_refresh: bool,
    /// Static per-host model price overrides layered on top of disk overrides.
    pub pricing_overrides: BTreeMap<String, ModelPriceOverride>,
    /// Maximum length of a single JSONL line buffered into memory (default: 4 MiB).
    pub max_line_bytes: usize,
    /// Maximum bytes read from a single file in one scan pass (default: 32 MiB).
    pub max_bytes_per_file_per_scan: u64,
    /// Maximum directory recursion depth under each log root (default: 16).
    pub max_dir_depth: usize,
}

impl UsageLedgerConfig {
    /// Default single-line buffer cap (4 MiB).
    pub const DEFAULT_MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
    /// Default per-file read budget per scan pass (32 MiB).
    pub const DEFAULT_MAX_BYTES_PER_FILE_PER_SCAN: u64 = 32 * 1024 * 1024;
    /// Default maximum recursion depth when discovering logs.
    pub const DEFAULT_MAX_DIR_DEPTH: usize = 16;

    /// Build a standard configuration from `home_dir` and optional `data_dir`.
    pub fn new(home_dir: impl Into<PathBuf>, data_dir: Option<PathBuf>) -> Self {
        let cursor_path = data_dir
            .as_ref()
            .map(|d| d.join("usage-ledger-cursor.json"));
        let pricing_cache_path = data_dir
            .as_ref()
            .map(|d| d.join("usage-pricing-cache.json"));
        let pricing_overrides_path = data_dir
            .as_ref()
            .map(|d| d.join("usage-pricing-overrides.json"));
        Self {
            home_dir: home_dir.into(),
            data_dir,
            codex_sessions_dir: None,
            claude_projects_dir: None,
            gemini_logs_dir: None,
            antigravity_logs_dir: None,
            opencode_data_dir: None,
            cursor_logs_dir: None,
            grok_logs_dir: None,
            pi_sessions_dir: None,
            omo_sessions_dir: None,
            cursor_path,
            pricing_cache_path,
            pricing_overrides_path,
            pricing_url: DEFAULT_LITELLM_PRICING_URL.to_owned(),
            pricing_cache_ttl: DEFAULT_PRICING_CACHE_TTL,
            pricing_auto_refresh: false,
            pricing_overrides: BTreeMap::new(),
            max_line_bytes: Self::DEFAULT_MAX_LINE_BYTES,
            max_bytes_per_file_per_scan: Self::DEFAULT_MAX_BYTES_PER_FILE_PER_SCAN,
            max_dir_depth: Self::DEFAULT_MAX_DIR_DEPTH,
        }
    }

    /// Effective directory scanned for Codex session logs.
    pub fn effective_codex_dir(&self) -> PathBuf {
        self.codex_sessions_dir
            .clone()
            .unwrap_or_else(|| self.home_dir.join(".codex").join("sessions"))
    }

    /// Effective directory scanned for Claude project logs.
    pub fn effective_claude_dir(&self) -> PathBuf {
        self.claude_projects_dir
            .clone()
            .unwrap_or_else(|| self.home_dir.join(".claude").join("projects"))
    }

    /// Effective directory scanned for Gemini CLI session logs.
    pub fn effective_gemini_dir(&self) -> PathBuf {
        self.gemini_logs_dir
            .clone()
            .unwrap_or_else(|| self.home_dir.join(".gemini"))
    }

    /// Primary effective directory scanned for Antigravity logs.
    pub fn effective_antigravity_dir(&self) -> PathBuf {
        self.antigravity_logs_dir
            .clone()
            .unwrap_or_else(|| self.home_dir.join(".antigravity"))
    }

    /// All effective directories scanned for Antigravity logs. When `antigravity_logs_dir`
    /// is unset, scans both `<home_dir>/.antigravity` and `<home_dir>/.gemini/antigravity`.
    pub fn effective_antigravity_dirs(&self) -> Vec<PathBuf> {
        if let Some(dir) = &self.antigravity_logs_dir {
            vec![dir.clone()]
        } else {
            vec![
                self.home_dir.join(".antigravity"),
                self.home_dir.join(".gemini").join("antigravity"),
            ]
        }
    }

    /// Effective data directory scanned for OpenCode usage logs and SQLite databases.
    pub fn effective_opencode_dir(&self) -> PathBuf {
        self.opencode_data_dir
            .clone()
            .unwrap_or_else(|| self.home_dir.join(".local").join("share").join("opencode"))
    }

    /// Effective directory scanned for Cursor usage logs.
    pub fn effective_cursor_dir(&self) -> PathBuf {
        self.cursor_logs_dir
            .clone()
            .unwrap_or_else(|| self.home_dir.join(".cursor"))
    }

    /// Effective directory scanned for Grok CLI usage logs.
    pub fn effective_grok_dir(&self) -> PathBuf {
        self.grok_logs_dir
            .clone()
            .unwrap_or_else(|| self.home_dir.join(".grok"))
    }

    /// Effective directory scanned for Pi session history.
    pub fn effective_pi_dir(&self) -> PathBuf {
        self.pi_sessions_dir
            .clone()
            .unwrap_or_else(|| self.home_dir.join(".pi").join("agent").join("sessions"))
    }

    /// Effective directory scanned for OMO session history.
    pub fn effective_omo_dir(&self) -> PathBuf {
        self.omo_sessions_dir
            .clone()
            .unwrap_or_else(|| self.home_dir.join(".omo").join("agent").join("sessions"))
    }

    /// Resolve the Pi and OMO session directories from the host's environment the way Pi and OMO do (v1
    /// `resolvePiSessionsDir`, packages/provider-pi/src/server/usage.ts:224-236; `resolveOmoSessionsDir` and
    /// `resolveOmoAgentDir`, profile.ts:46-71; OMO's `settings.json` `sessionDir`, usage.ts:156-176 @ 916b5ccc1b2).
    /// Explicit fields win. Only absolute and `~` paths count: a relative path depends on the agent's working
    /// directory and cannot be found reliably (v1 docs/user/usage.md).
    pub fn with_env(mut self, lookup: impl Fn(&str) -> Option<String>) -> Self {
        let home = self.home_dir.clone();
        let get = |key: &str| {
            lookup(key)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        let path = |raw: &str| expand_home_path(raw, &home);
        if self.pi_sessions_dir.is_none() {
            self.pi_sessions_dir = match get("PI_CODING_AGENT_SESSION_DIR") {
                Some(dir) => path(&dir),
                None => get("PI_CODING_AGENT_DIR")
                    .and_then(|dir| path(&dir))
                    .map(|agent| agent.join("sessions")),
            };
        }
        if self.omo_sessions_dir.is_none() {
            let agent_dir = [
                "OMO_CODING_AGENT_DIR",
                "SENPI_CODING_AGENT_DIR",
                "PI_CODING_AGENT_DIR",
            ]
            .into_iter()
            .find_map(get)
            .and_then(|dir| path(&dir))
            .unwrap_or_else(|| home.join(".omo").join("agent"));
            let session_dir = get("OMO_CODING_AGENT_SESSION_DIR")
                .or_else(|| omo_settings_session_dir(&agent_dir));
            self.omo_sessions_dir = Some(
                session_dir
                    .and_then(|dir| path(&dir))
                    .unwrap_or_else(|| agent_dir.join("sessions")),
            );
        }
        self
    }

    /// [Self::with_env] over this process's environment (named variables only).
    pub fn with_process_env(self) -> Self {
        self.with_env(|key| std::env::var(key).ok())
    }
}

/// `~` and `~/...` against `home`; other relative paths are refused.
fn expand_home_path(raw: &str, home: &std::path::Path) -> Option<PathBuf> {
    if raw == "~" {
        return Some(home.to_path_buf());
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return Some(home.join(rest));
    }
    let candidate = PathBuf::from(raw);
    candidate.is_absolute().then_some(candidate)
}

/// OMO's `<agent dir>/settings.json` `sessionDir`, when present.
fn omo_settings_session_dir(agent_dir: &std::path::Path) -> Option<String> {
    let raw = std::fs::read_to_string(agent_dir.join("settings.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    value
        .get("sessionDir")
        .and_then(serde_json::Value::as_str)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}
