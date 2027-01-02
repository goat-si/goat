//! Canonical `MIG-15` usage, quota, fleet, and home-widget data types.
//!
//! Shared between iOS (`LiveGoatCoreClient+Usage.swift`, `UsageModels.swift`) and Android
//! (`UsageModels.kt`, `SubscriptionUsageWidgetModel.kt`).

use serde::{Deserialize, Serialize};

use super::time::ResetCountdown;

/// Canonical provider display & chart stacking order (`usageProviders.ts:4-14`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UsageProviderKind {
    Codex,
    Claude,
    Grok,
    Cursor,
    Opencode,
    Antigravity,
    Pi,
    Omo,
    Muse,
}

impl UsageProviderKind {
    pub const DISPLAY_ORDER: [Self; 9] = [
        Self::Codex,
        Self::Claude,
        Self::Grok,
        Self::Cursor,
        Self::Opencode,
        Self::Antigravity,
        Self::Pi,
        Self::Omo,
        Self::Muse,
    ];

    pub const TRACKED_WIDGET_PROVIDERS: [Self; 2] = [Self::Codex, Self::Claude];

    pub fn id(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Grok => "grok",
            Self::Cursor => "cursor",
            Self::Opencode => "opencode",
            Self::Antigravity => "antigravity",
            Self::Pi => "pi",
            Self::Omo => "omo",
            Self::Muse => "muse",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Grok => "Grok Build",
            Self::Cursor => "Cursor",
            Self::Opencode => "OpenCode",
            Self::Antigravity => "Antigravity",
            Self::Pi => "Pi",
            Self::Omo => "OmO",
            Self::Muse => "Muse Code",
        }
    }

    pub fn widget_label(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Grok => "Grok",
            Self::Omo => "Omo",
            Self::Muse => "Muse",
            other => other.label(),
        }
    }

    pub fn display_rank(self) -> usize {
        match self {
            Self::Codex => 0,
            Self::Claude => 1,
            Self::Grok => 2,
            Self::Cursor => 3,
            Self::Opencode => 4,
            Self::Antigravity => 5,
            Self::Pi => 6,
            Self::Omo => 7,
            Self::Muse => 8,
        }
    }

    /// Normalizes every alias accepted by iOS `LiveGoatCoreClient+Usage.swift` and Android
    /// `UsageModels.kt`.
    pub fn parse_alias(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "codex" | "openai" | "openai-codex" | "openai_codex" => Some(Self::Codex),
            "claude" | "claude_code" | "claude-code" | "claudeagent" | "claude-agent"
            | "claude_agent" | "anthropic" => Some(Self::Claude),
            "grok" | "grok_build" | "grok-build" | "xai" => Some(Self::Grok),
            "cursor" => Some(Self::Cursor),
            "opencode" | "open_code" | "open-code" => Some(Self::Opencode),
            "antigravity" | "gemini" | "google" => Some(Self::Antigravity),
            "pi" => Some(Self::Pi),
            "omo" => Some(Self::Omo),
            "muse" | "muse_code" | "muse-code" => Some(Self::Muse),
            _ => None,
        }
    }
}

/// Quota window class (`session`, `weekly`, `other`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum UsageLimitWindowKind {
    Session,
    Weekly,
    #[default]
    Other,
}

impl UsageLimitWindowKind {
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Weekly => "weekly",
            Self::Other => "other",
        }
    }

    pub fn sort_rank(self) -> i32 {
        match self {
            Self::Session => 0,
            Self::Weekly => 1,
            Self::Other => 2,
        }
    }

    pub fn parse_opt(raw: Option<&str>) -> Self {
        match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("session") => Self::Session,
            Some("weekly") => Self::Weekly,
            _ => Self::Other,
        }
    }
}

/// Account-level rate-limit status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum UsageLimitStatus {
    Ready,
    Blocked,
    #[default]
    Unknown,
    Paused,
    Reauth,
}

/// Token & cost rollup totals for an environment or fleet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UsageTotals {
    pub total_tokens: i64,
    pub cost_usd: f64,
    pub sessions: i32,
    pub cached_input_tokens: i64,
    pub uncached_input_tokens: i64,
    pub cache_creation_tokens: i64,
    pub output_tokens: i64,
    pub reasoning_tokens: i64,
    pub cache_savings_usd: f64,
    pub unpriced_share: f64,
    pub records: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageProviderAmount {
    pub provider: UsageProviderKind,
    pub total_tokens: i64,
    pub cost_usd: f64,
    #[serde(default)]
    pub sessions: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageModelRow {
    pub id: String,
    pub provider: UsageProviderKind,
    pub model: String,
    pub total_tokens: i64,
    /// None when the price of the model is not known.
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageBucket {
    pub key: String,
    pub total_tokens: i64,
    pub cost_usd: f64,
    #[serde(default)]
    pub sessions: i32,
    #[serde(default)]
    pub by_provider: Vec<UsageProviderAmount>,
}

impl UsageBucket {
    pub(super) fn empty(key: &str) -> Self {
        Self {
            key: key.to_owned(),
            total_tokens: 0,
            cost_usd: 0.0,
            sessions: 0,
            by_provider: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageResetCredits {
    pub available_count: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<String>,
    #[serde(default)]
    pub can_manage: bool,
}

/// Normalized quota window with computed remaining %, countdown, and even-pace remaining %.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageLimitWindow {
    pub id: String,
    pub label: String,
    pub kind: UsageLimitWindowKind,
    pub used_percent: f64,
    pub remaining_percent: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at_epoch_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_duration_mins: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restores_percent: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at_epoch_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exhausted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub countdown: Option<ResetCountdown>,
}

/// Normalized provider quota account record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageLimitAccount {
    pub id: String,
    pub provider: UsageProviderKind,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    pub status: UsageLimitStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_at_epoch_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default)]
    pub windows: Vec<UsageLimitWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_credits: Option<UsageResetCredits>,
    #[serde(default)]
    pub signed_in_labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zero_spend_cap: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at_epoch_ms: Option<i64>,
    #[serde(default = "crate::text_util::default_true")]
    pub aggregated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_hex: Option<String>,
}

impl UsageLimitAccount {
    pub fn is_counted_for_widget(&self) -> bool {
        self.aggregated
            && !matches!(
                self.status,
                UsageLimitStatus::Paused | UsageLimitStatus::Reauth
            )
    }
}

/// Projected single-environment usage & quota summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UsageEnvironmentSummary {
    pub environment_id: String,
    pub label: String,
    #[serde(default = "crate::text_util::default_true")]
    pub enabled: bool,
    #[serde(default = "crate::text_util::default_true")]
    pub connected: bool,
    #[serde(default)]
    pub hub_enabled: bool,
    #[serde(default)]
    pub has_summary: bool,
    #[serde(default)]
    pub totals: UsageTotals,
    #[serde(default)]
    pub providers: Vec<UsageProviderAmount>,
    #[serde(default)]
    pub models: Vec<UsageModelRow>,
    #[serde(default)]
    pub daily: Vec<UsageBucket>,
    #[serde(default)]
    pub hourly: Vec<UsageBucket>,
    #[serde(default)]
    pub limits: Vec<UsageLimitAccount>,
    #[serde(default)]
    pub configured_widget_providers: Vec<UsageProviderKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UsageFleetThreadState {
    Running,
    Attention,
    Reported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageFleetThread {
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_id: Option<String>,
    pub title: String,
    pub state: UsageFleetThreadState,
    pub agent_label: String,
    #[serde(default)]
    pub subagent_count: i32,
    pub provider: UsageProviderKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageFleetCloudRun {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_id: Option<String>,
    pub provider_label: String,
    pub title: String,
    pub status_label: String,
    pub is_running: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageFleetMachine {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_id: Option<String>,
    pub label: String,
    pub answering: bool,
    pub connection_label: String,
    #[serde(default)]
    pub threads: Vec<UsageFleetThread>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UsageFleetOverview {
    #[serde(default)]
    pub machines: Vec<UsageFleetMachine>,
    #[serde(default)]
    pub cloud_runs: Vec<UsageFleetCloudRun>,
    #[serde(default)]
    pub ssh_launch_count: i32,
    #[serde(default)]
    pub checking_remote_hosts: bool,
}

/// Aggregated multi-environment fleet usage summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetUsageAggregation {
    pub environment_count: i32,
    pub connected_environment_count: i32,
    pub totals: UsageTotals,
    pub providers: Vec<UsageProviderAmount>,
    pub models: Vec<UsageModelRow>,
    pub daily: Vec<UsageBucket>,
    pub hourly: Vec<UsageBucket>,
    pub limits: Vec<UsageLimitAccount>,
    pub machine_count: i32,
    pub answering_machine_count: i32,
    pub disconnected_machine_count: i32,
    pub running_total: i32,
    pub attention_total: i32,
    pub active_cloud_run_count: i32,
    pub computed_at_epoch_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetAccount {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetWindow {
    pub kind: UsageLimitWindowKind,
    pub label: String,
    pub remaining: i32,
    pub is_low_remaining: bool,
    pub reset: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at_epoch_ms: Option<i64>,
    #[serde(default)]
    pub is_upcoming_reset: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<WidgetAccount>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetProviderState {
    pub name: String,
    pub detail: String,
    pub windows: Vec<WidgetWindow>,
    pub expires_at: i64,
    pub total_windows: i32,
}

/// Canonical home-screen widget snapshot matching Android `SubscriptionUsageWidgetSnapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetSnapshot {
    pub url: String,
    pub checked_at: i64,
    pub providers: Option<Vec<WidgetProviderState>>,
}

/// Versioned JSON envelope (`schemaVersion: 1`) for compact FFI payloads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageQueueEnvelope<T> {
    pub schema_version: i32,
    pub kind: String,
    pub data: T,
}
