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
    /// False for an attempt the provider refused (or that was aborted before it cost anything). It
    /// counts in no total and is stored apart from the events (see [FileCursor::refused]).
    ///
    /// [FileCursor::refused]: super::cursor::FileCursor::refused
    #[serde(default = "accepted", skip_serializing_if = "is_accepted")]
    pub accepted: bool,
    /// Names the account the usage was billed to, when the host knows it: a hash of the provider
    /// instance, never of a credential.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_header_id: Option<String>,
}

fn accepted() -> bool {
    true
}

fn is_accepted(accepted: &bool) -> bool {
    *accepted
}

impl UsageEvent {
    /// Merge a newer or duplicated observation of the same logical message into `self`
    /// using per-field token maximums. An accepted observation replaces a refused one.
    pub fn merge_duplicate(&mut self, other: &Self) {
        if self.accepted != other.accepted {
            if other.accepted {
                *self = other.clone();
            }
            return;
        }
        if self.credential_header_id.is_none() {
            self.credential_header_id = other.credential_header_id.clone();
        }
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
    /// Distinct sessions of this provider with usage on this day.
    #[serde(default)]
    pub session_count: u64,
    pub aggregate: UsageAggregate,
}

/// Usage aggregated for a single `(hour, provider)` pair (`hour` formatted `YYYY-MM-DDTHH` in the
/// same time zone as [DailyUsageRow::day]). Filled on the [UsageWindow::Today] bucket only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HourlyUsageRow {
    pub hour: String,
    pub provider: UsageProvider,
    /// Distinct sessions of this provider with usage in this hour.
    pub session_count: u64,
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
    /// Hourly rows of the current day, on the [UsageWindow::Today] bucket only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by_hour: Vec<HourlyUsageRow>,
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
    /// Optional explicit Codex home override (populated from `CODEX_HOME` in [`Self::with_env`];
    /// defaults to `<home_dir>/.codex`).
    pub codex_home_dir: Option<PathBuf>,
    /// Optional explicit Codex sessions root (defaults to `<codex_home>/sessions` plus
    /// `<codex_home>/archived_sessions` and configured profile homes under `<data_dir>/providers/codex`).
    pub codex_sessions_dir: Option<PathBuf>,
    /// Optional explicit Claude projects root (defaults to `<home_dir>/.claude/projects`,
    /// `<home_dir>/.config/claude/projects`, and `CLAUDE_CONFIG_DIR` entries).
    pub claude_projects_dir: Option<PathBuf>,
    /// Optional Claude config directories (from `CLAUDE_CONFIG_DIR`, comma-separated), each
    /// scanned under `<dir>/projects`.
    pub claude_config_dirs: Vec<PathBuf>,
    /// Optional explicit Gemini CLI root (defaults to `<home_dir>/.gemini` and `GEMINI_CLI_HOME`).
    pub gemini_logs_dir: Option<PathBuf>,
    /// Optional Gemini CLI home directory (from `GEMINI_CLI_HOME`).
    pub gemini_home_dir: Option<PathBuf>,
    /// Optional explicit Antigravity logs root (defaults to `<home_dir>/.antigravity`,
    /// `<home_dir>/.gemini/antigravity`, `<home_dir>/.gemini/antigravity-cli`, and
    /// `<data_dir>/providers/antigravity/**/conversations/*.db`).
    pub antigravity_logs_dir: Option<PathBuf>,
    /// Optional explicit OpenCode data directory (defaults to `<home_dir>/.local/share/opencode`).
    pub opencode_data_dir: Option<PathBuf>,
    /// Optional OpenCode data directories resolved from `OPENCODE_DATA_DIR` / `XDG_DATA_HOME`.
    pub opencode_data_dirs: Vec<PathBuf>,
    /// Optional explicit Cursor logs root (defaults to `<home_dir>/.cursor` or `CURSOR_CONFIG_DIR`).
    pub cursor_logs_dir: Option<PathBuf>,
    /// Optional explicit Grok logs root (defaults to `<home_dir>/.grok` or `GROK_HOME`).
    pub grok_logs_dir: Option<PathBuf>,
    /// Optional Muse home directory (defaults to `<home_dir>/.muse` or `MUSE_HOME`).
    pub muse_home_dir: Option<PathBuf>,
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
    /// Raw event retention window in days for SQLite-backed ledgers (default: `Some(90)`).
    /// Eligible raw events older than this window (plus safety margin) are collapsed into durable
    /// `rollup_frozen_buckets` and pruned from `events` and `rollup_resolved_keys`. Set to `None`
    /// to retain all raw events indefinitely (e.g. for historical raw-event parity tests).
    pub raw_event_retention_days: Option<u32>,
}

impl UsageLedgerConfig {
    /// Default single-line buffer cap (4 MiB).
    pub const DEFAULT_MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
    /// Default per-file read budget per scan pass (32 MiB).
    pub const DEFAULT_MAX_BYTES_PER_FILE_PER_SCAN: u64 = 32 * 1024 * 1024;
    /// Default maximum recursion depth when discovering logs.
    pub const DEFAULT_MAX_DIR_DEPTH: usize = 16;
    /// Default raw event retention window (90 days, matching `UsageWindow::Quarter90d`).
    pub const DEFAULT_RAW_EVENT_RETENTION_DAYS: u32 = 90;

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
            codex_home_dir: None,
            codex_sessions_dir: None,
            claude_projects_dir: None,
            claude_config_dirs: Vec::new(),
            gemini_logs_dir: None,
            gemini_home_dir: None,
            antigravity_logs_dir: None,
            opencode_data_dir: None,
            opencode_data_dirs: Vec::new(),
            cursor_logs_dir: None,
            grok_logs_dir: None,
            muse_home_dir: None,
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
            raw_event_retention_days: Some(Self::DEFAULT_RAW_EVENT_RETENTION_DAYS),
        }
    }

    /// Primary effective directory scanned for Codex session logs.
    pub fn effective_codex_dir(&self) -> PathBuf {
        self.codex_sessions_dir.clone().unwrap_or_else(|| {
            self.codex_home_dir
                .clone()
                .unwrap_or_else(|| self.home_dir.join(".codex"))
                .join("sessions")
        })
    }

    /// All effective directories scanned for Codex session logs.
    ///
    /// When `codex_sessions_dir` is explicitly configured, scans only that directory. Otherwise
    /// scans `<codex_home>/sessions`, `<codex_home>/archived_sessions` (respecting `CODEX_HOME`),
    /// any per-instance Codex profile homes under `<data_dir>/providers/codex/*/{sessions,archived_sessions}`,
    /// and the private homes of further accounts under `<data_dir>/provider-homes/*`. A private home can link
    /// its sessions to the shared home's, so each folder counts once, by its canonical path.
    pub fn effective_codex_dirs(&self) -> Vec<PathBuf> {
        if let Some(explicit) = &self.codex_sessions_dir {
            return vec![explicit.clone()];
        }
        let codex_home = self
            .codex_home_dir
            .clone()
            .unwrap_or_else(|| self.home_dir.join(".codex"));
        let mut dirs = vec![
            codex_home.join("sessions"),
            codex_home.join("archived_sessions"),
        ];
        if let Some(data_dir) = self.data_dir.as_deref() {
            let profiles_root = data_dir.join("providers").join("codex");
            if let Ok(rd) = std::fs::read_dir(&profiles_root) {
                let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
                entries.sort_by_key(std::fs::DirEntry::file_name);
                for entry in entries {
                    let Ok(ft) = entry.file_type() else {
                        continue;
                    };
                    if !ft.is_dir() || ft.is_symlink() {
                        continue;
                    }
                    let profile = entry.path();
                    dirs.push(profile.join("sessions"));
                    dirs.push(profile.join("archived_sessions"));
                }
            }
            if let Ok(rd) = std::fs::read_dir(data_dir.join("provider-homes")) {
                let mut homes: Vec<_> = rd
                    .filter_map(Result::ok)
                    .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                    .collect();
                homes.sort_by_key(std::fs::DirEntry::file_name);
                dirs.extend(
                    homes
                        .iter()
                        .flat_map(|home| {
                            ["sessions", "archived_sessions"].map(|d| home.path().join(d))
                        })
                        .filter(|dir| dir.is_dir()),
                );
            }
        }
        let mut seen = std::collections::HashSet::new();
        dirs.retain(|dir| seen.insert(dir.canonicalize().unwrap_or_else(|_| dir.clone())));
        dirs
    }

    /// Primary effective directory scanned for Claude project logs.
    pub fn effective_claude_dir(&self) -> PathBuf {
        self.claude_projects_dir
            .clone()
            .unwrap_or_else(|| self.home_dir.join(".claude").join("projects"))
    }

    /// All effective directories scanned for Claude Code project logs.
    ///
    /// When `claude_projects_dir` is explicitly configured, scans only that directory. Otherwise
    /// scans any `CLAUDE_CONFIG_DIR` entries (`<dir>/projects`), `<home>/.claude/projects`,
    /// `<home>/.config/claude/projects`, and per-instance profiles under
    /// `<data_dir>/providers/claude/*/projects`.
    pub fn effective_claude_dirs(&self) -> Vec<PathBuf> {
        if let Some(explicit) = &self.claude_projects_dir {
            return vec![explicit.clone()];
        }
        let mut dirs = Vec::new();
        let mut push_unique = |p: PathBuf| {
            if !dirs.contains(&p) {
                dirs.push(p);
            }
        };
        for cfg_dir in &self.claude_config_dirs {
            push_unique(cfg_dir.join("projects"));
        }
        push_unique(self.home_dir.join(".claude").join("projects"));
        push_unique(
            self.home_dir
                .join(".config")
                .join("claude")
                .join("projects"),
        );
        if let Some(data_dir) = self.data_dir.as_deref() {
            let profiles_root = data_dir.join("providers").join("claude");
            if let Ok(rd) = std::fs::read_dir(&profiles_root) {
                let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
                entries.sort_by_key(std::fs::DirEntry::file_name);
                for entry in entries {
                    let Ok(ft) = entry.file_type() else {
                        continue;
                    };
                    if !ft.is_dir() || ft.is_symlink() {
                        continue;
                    }
                    push_unique(entry.path().join("projects"));
                }
            }
        }
        dirs
    }

    /// Primary effective directory scanned for Gemini CLI session logs.
    pub fn effective_gemini_dir(&self) -> PathBuf {
        self.gemini_logs_dir
            .clone()
            .unwrap_or_else(|| self.home_dir.join(".gemini"))
    }

    /// All effective directories scanned for Gemini CLI session logs (respecting `GEMINI_CLI_HOME`).
    pub fn effective_gemini_dirs(&self) -> Vec<PathBuf> {
        if let Some(explicit) = &self.gemini_logs_dir {
            return vec![explicit.clone()];
        }
        let mut dirs = Vec::new();
        let mut push_unique = |p: PathBuf| {
            if !dirs.contains(&p) {
                dirs.push(p);
            }
        };
        if let Some(ghome) = &self.gemini_home_dir {
            if ghome.file_name().is_some_and(|name| name == ".gemini") {
                push_unique(ghome.clone());
            } else {
                push_unique(ghome.join(".gemini"));
            }
        }
        push_unique(self.home_dir.join(".gemini"));
        dirs
    }

    /// Primary effective directory scanned for Antigravity logs.
    pub fn effective_antigravity_dir(&self) -> PathBuf {
        self.antigravity_logs_dir
            .clone()
            .unwrap_or_else(|| self.home_dir.join(".antigravity"))
    }

    /// All effective directories scanned for Antigravity logs. When `antigravity_logs_dir`
    /// is unset, scans `<home_dir>/.antigravity`, `<home_dir>/.gemini/antigravity`, and
    /// `<home_dir>/.gemini/antigravity-cli`.
    pub fn effective_antigravity_dirs(&self) -> Vec<PathBuf> {
        if let Some(dir) = &self.antigravity_logs_dir {
            vec![dir.clone()]
        } else {
            vec![
                self.home_dir.join(".antigravity"),
                self.home_dir.join(".gemini").join("antigravity"),
                self.home_dir.join(".gemini").join("antigravity-cli"),
            ]
        }
    }

    /// Primary effective data directory scanned for OpenCode usage logs and SQLite databases.
    pub fn effective_opencode_dir(&self) -> PathBuf {
        self.opencode_data_dir
            .clone()
            .or_else(|| self.opencode_data_dirs.first().cloned())
            .unwrap_or_else(|| self.home_dir.join(".local").join("share").join("opencode"))
    }

    /// All effective data directories scanned for OpenCode usage logs and SQLite databases
    /// (respecting `OPENCODE_DATA_DIR`, `XDG_DATA_HOME`, and macOS Application Support).
    pub fn effective_opencode_dirs(&self) -> Vec<PathBuf> {
        if let Some(explicit) = &self.opencode_data_dir {
            return vec![explicit.clone()];
        }
        if !self.opencode_data_dirs.is_empty() {
            return self.opencode_data_dirs.clone();
        }
        let xdg_dir = self.home_dir.join(".local").join("share").join("opencode");
        // macOS also keeps OpenCode data under Application Support; every other OS has one folder
        // (built per OS so neither build carries an unused `mut`).
        #[cfg(target_os = "macos")]
        {
            let macos_dir = self
                .home_dir
                .join("Library")
                .join("Application Support")
                .join("opencode");
            if macos_dir != xdg_dir {
                return vec![xdg_dir, macos_dir];
            }
        }
        vec![xdg_dir]
    }

    /// Effective directory scanned for Muse session history (`<muse_home>/sessions`).
    pub fn effective_muse_dir(&self) -> PathBuf {
        self.muse_home_dir
            .clone()
            .unwrap_or_else(|| self.home_dir.join(".muse"))
            .join("sessions")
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

    /// Every directory scanned for OMO session history: [Self::effective_omo_dir], then ~/.omo/sessions, where
    /// older versions kept it. Once when both are the same folder.
    pub fn effective_omo_dirs(&self) -> Vec<PathBuf> {
        let real = |dir: &PathBuf| std::fs::canonicalize(dir).unwrap_or_else(|_| dir.clone());
        let current = self.effective_omo_dir();
        let older = self.home_dir.join(".omo").join("sessions");
        if real(&current) == real(&older) {
            vec![current]
        } else {
            vec![current, older]
        }
    }

    /// The directory OMO keeps its session history in now.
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
        if self.codex_sessions_dir.is_none()
            && self.codex_home_dir.is_none()
            && let Some(dir) = get("CODEX_HOME").and_then(|raw| path(&raw))
        {
            self.codex_home_dir = Some(dir);
        }
        if self.claude_projects_dir.is_none()
            && self.claude_config_dirs.is_empty()
            && let Some(raw) = get("CLAUDE_CONFIG_DIR")
        {
            for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                if let Some(dir) = path(part)
                    && !self.claude_config_dirs.contains(&dir)
                {
                    self.claude_config_dirs.push(dir);
                }
            }
        }
        if self.gemini_logs_dir.is_none()
            && self.gemini_home_dir.is_none()
            && let Some(dir) = get("GEMINI_CLI_HOME")
                .or_else(|| get("GEMINI_HOME"))
                .and_then(|raw| path(&raw))
        {
            self.gemini_home_dir = Some(dir);
        }
        if self.antigravity_logs_dir.is_none()
            && let Some(dir) = get("ANTIGRAVITY_HOME").and_then(|raw| path(&raw))
        {
            self.antigravity_logs_dir = Some(dir);
        }
        if self.opencode_data_dir.is_none() && self.opencode_data_dirs.is_empty() {
            if let Some(raw) = get("OPENCODE_DATA_DIR") {
                for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    if let Some(dir) = path(part)
                        && !self.opencode_data_dirs.contains(&dir)
                    {
                        self.opencode_data_dirs.push(dir);
                    }
                }
            } else if let Some(xdg) = get("XDG_DATA_HOME").and_then(|raw| path(&raw)) {
                self.opencode_data_dirs.push(xdg.join("opencode"));
            }
        }
        if self.cursor_logs_dir.is_none()
            && let Some(dir) = get("CURSOR_CONFIG_DIR")
                .or_else(|| get("CURSOR_DATA_DIR"))
                .and_then(|raw| path(&raw))
        {
            self.cursor_logs_dir = Some(dir);
        }
        if self.grok_logs_dir.is_none()
            && let Some(dir) = get("GROK_HOME").and_then(|raw| path(&raw))
        {
            self.grok_logs_dir = Some(dir);
        }
        if self.muse_home_dir.is_none()
            && let Some(dir) = get("MUSE_HOME").and_then(|raw| path(&raw))
        {
            self.muse_home_dir = Some(dir);
        }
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
                "OMP_CODING_AGENT_DIR",
                "SENPI_CODING_AGENT_DIR",
                "PI_CODING_AGENT_DIR",
            ]
            .into_iter()
            .find_map(get)
            .and_then(|dir| path(&dir))
            .unwrap_or_else(|| home.join(".omo").join("agent"));
            let session_dir = get("OMO_CODING_AGENT_SESSION_DIR")
                .or_else(|| get("SENPI_CODING_AGENT_SESSION_DIR"))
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
