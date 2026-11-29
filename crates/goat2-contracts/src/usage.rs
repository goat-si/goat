//! Token usage lifted from v1 providerRuntime.ts:260-284.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsageCost {
    #[ts(type = "number")]
    #[schemars(with = "f64")]
    pub amount: serde_json::Number,
    #[serde(with = "crate::serde_util::currency")]
    #[ts(as = "String")]
    #[schemars(with = "String")]
    #[schemars(
        length(min = 1, max = 32),
        regex(
            pattern = r"^[^\t\n\v\f\r \u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000\ufeff](?:[\s\S]*[^\t\n\v\f\r \u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000\ufeff])?$"
        )
    )]
    pub currency: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadTokenUsageSnapshot {
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub used_tokens: u64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt "
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>")]
    pub total_processed_tokens: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::positive_safe_u64_opt "
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>", range(min = 1))]
    pub max_tokens: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt "
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>")]
    pub input_tokens: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt "
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>")]
    pub cached_input_tokens: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt "
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>")]
    pub output_tokens: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt "
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>")]
    pub reasoning_output_tokens: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt "
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>")]
    pub last_used_tokens: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt "
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>")]
    pub last_input_tokens: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt "
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>")]
    pub last_cached_input_tokens: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt "
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>")]
    pub last_output_tokens: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt "
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>")]
    pub last_reasoning_output_tokens: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt "
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>")]
    pub tool_uses: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt "
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>")]
    pub duration_ms: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::positive_safe_u64_opt "
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>", range(min = 1))]
    pub auto_compact_threshold: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub compacts_automatically: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cost: Option<TokenUsageCost>,
}

crate::open_enum! {
    /// v1 `ServerProviderUsageWindow.kind`.
    pub enum UsageWindowKind {
    Session => "session",
    Weekly => "weekly",
    Monthly => "monthly",
    Other => "other",
    }
}

/// v1 `ServerProviderUsageWindow` (subset): one rate-limit window of an account, e.g. "Weekly".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsageWindow {
    /// Stable per provider, so a sparse update merges with a full probe.
    pub id: String,
    pub kind: UsageWindowKind,
    pub label: String,
    /// When present, this limit applies only to these provider model ids.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model_ids: Option<Vec<String>>,
    /// 0 to 100.
    #[serde(with = "crate::serde_util::percent")]
    #[ts(as = "f64")]
    #[schemars(with = "f64", range(min = 0.0, max = 100.0))]
    pub used_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resets_at: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>")]
    pub window_duration_mins: Option<u64>,
    /// The engine's own verdict; `false` wins over a full percentage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub exhausted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub observed_at: Option<String>,
}

/// The latest rate limits the host saw for one provider instance (and account), from engine
/// events only (v1 `account.rate-limits.updated`, `ServerProviderUsageLimits` subset). Feeds the
/// composer usage ring; nothing is fetched when a menu opens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsageSnapshot {
    pub provider_instance_id: crate::ids::ProviderInstanceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_id: Option<String>,
    pub checked_at: String,
    pub windows: Vec<ProviderUsageWindow>,
}

/// Provider usage safe for a providers frame. Account identifiers never cross the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderWireUsage {
    pub provider_instance_id: crate::ids::ProviderInstanceId,
    pub checked_at: String,
    pub windows: Vec<ProviderUsageWindow>,
}

impl From<ProviderUsageSnapshot> for ProviderWireUsage {
    fn from(value: ProviderUsageSnapshot) -> Self {
        Self {
            provider_instance_id: value.provider_instance_id,
            checked_at: value.checked_at,
            windows: value.windows,
        }
    }
}
