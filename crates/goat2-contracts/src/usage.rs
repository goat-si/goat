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

crate::open_enum! {
    /// How far to trust a usage snapshot (GOAT 2; absent = the last observation succeeded).
    pub enum ProviderUsageStatus {
    /// The driver's latest read failed; `windows` are the last ones the driver still holds, or
    /// empty when it holds none.
    Unavailable => "unavailable",
    /// Set by the host only: the session that produced the snapshot ended without a newer
    /// report. It replaces `unavailable` too: the session that could report again is gone. The
    /// host records a driver-sent `stale` as absent and logs it once, so a driver cannot make a
    /// live session's usage look ended.
    Stale => "stale",
    }
}

/// Maximum character length of [`ProviderUsageSnapshot::status_detail`] and
/// [`ProviderWireUsage::status_detail`].
pub const MAX_USAGE_STATUS_DETAIL_CHARS: usize = 256;

fn is_hidden_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{061C}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

/// Normalize and bound a usage status detail string for safe single-line display.
///
/// Strips bidi/zero-width format characters, replaces control characters with spaces, collapses
/// whitespace runs into single ASCII spaces, trims, drops empty strings, and truncates strings
/// longer than [`MAX_USAGE_STATUS_DETAIL_CHARS`] to `MAX_USAGE_STATUS_DETAIL_CHARS - 1` characters
/// plus `'…'`.
pub fn sanitize_usage_status_detail(raw: Option<String>) -> Option<String> {
    let raw = raw?;
    let mut out = String::with_capacity(raw.len().min(MAX_USAGE_STATUS_DETAIL_CHARS));
    let mut pending_space = false;
    for c in raw.chars() {
        if is_hidden_format_char(c) {
            continue;
        }
        if c.is_control() || c.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(c);
        }
    }
    if out.is_empty() {
        return None;
    }
    if out.chars().count() > MAX_USAGE_STATUS_DETAIL_CHARS {
        let mut truncated: String = out
            .chars()
            .take(MAX_USAGE_STATUS_DETAIL_CHARS - 1)
            .collect();
        let trimmed_len = truncated.trim_end().len();
        truncated.truncate(trimmed_len);
        truncated.push('…');
        return Some(truncated);
    }
    Some(out)
}

/// The latest rate limits the host saw for one provider instance (and account), from engine
/// events only (v1 `account.rate-limits.updated`, `ServerProviderUsageLimits` subset). Feeds the
/// composer usage ring; nothing is fetched when a menu opens. `checkedAt` is when the driver
/// last handed these windows over. The Codex driver (lane B, goat2 b99b3a1138c) hands changed
/// windows over at once and unchanged ones again on an observation at least 60 s after that
/// session's last hand-over (a rate-limit update, or its one read when the session opens; a new
/// session hands its windows over at once), so `checkedAt` is the last time a session verified
/// them, up to 60 s behind its latest observation. A replayed frame
/// carries the stored value, not a fresh observation, so a UI labels it "as of checkedAt".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsageSnapshot {
    pub provider_instance_id: crate::ids::ProviderInstanceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_id: Option<String>,
    pub checked_at: String,
    pub windows: Vec<ProviderUsageWindow>,
    /// Absent-only (null invalid); older snapshots read as absent.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProviderUsageStatus")]
    pub status: Option<ProviderUsageStatus>,
    /// Concise, secret-free diagnostic detail (for example why `status` is `unavailable`);
    /// absent-only (null invalid); older snapshots read as absent.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub status_detail: Option<String>,
}

/// Provider usage safe for a providers frame. Account identifiers never cross the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderWireUsage {
    pub provider_instance_id: crate::ids::ProviderInstanceId,
    pub checked_at: String,
    pub windows: Vec<ProviderUsageWindow>,
    /// As [ProviderUsageSnapshot::status]; absent-only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProviderUsageStatus")]
    pub status: Option<ProviderUsageStatus>,
    /// Concise, secret-free diagnostic detail (for example why `status` is `unavailable`);
    /// absent-only (null invalid); older snapshots read as absent.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub status_detail: Option<String>,
}

impl From<ProviderUsageSnapshot> for ProviderWireUsage {
    fn from(value: ProviderUsageSnapshot) -> Self {
        Self {
            provider_instance_id: value.provider_instance_id,
            checked_at: value.checked_at,
            windows: value.windows,
            status: value.status,
            status_detail: sanitize_usage_status_detail(value.status_detail),
        }
    }
}

mod non_neg_f64 {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};

    pub fn check(value: f64) -> Result<f64, String> {
        if value.is_finite() && value >= 0.0 {
            Ok(value)
        } else {
            Err(format!(
                "expected a finite non-negative number, got {value}"
            ))
        }
    }

    pub fn serialize<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f64(check(*value).map_err(<S::Error as ser::Error>::custom)?)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
        check(f64::deserialize(deserializer)?).map_err(<D::Error as de::Error>::custom)
    }
}

mod non_neg_f64_opt {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};

    pub fn serialize<S: Serializer>(value: &Option<f64>, serializer: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(v) => serializer.serialize_some(
                &super::non_neg_f64::check(*v).map_err(<S::Error as ser::Error>::custom)?,
            ),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<f64>, D::Error> {
        let opt = Option::<f64>::deserialize(deserializer)?;
        match opt {
            Some(v) => super::non_neg_f64::check(v)
                .map(Some)
                .map_err(<D::Error as de::Error>::custom),
            None => Ok(None),
        }
    }
}

crate::open_enum! {
    /// Provider family recorded in the Usage Ledger.
    pub enum UsageLedgerProvider {
        Codex => "codex",
        Claude => "claude",
        Gemini => "gemini",
        Antigravity => "antigravity",
        OpenCode => "opencode",
        Cursor => "cursor",
        Grok => "grok",
        Other => "other",
    }
}

/// Time aggregation bucket for the Usage Ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum UsageLedgerWindow {
    Today,
    Week7d,
    Month30d,
    Quarter90d,
    All,
}

/// Aggregated token and USD cost totals for a window or group in the Usage Ledger.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageLedgerAggregate {
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub event_count: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub input_tokens: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub cache_read_tokens: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub cache_write_tokens: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub output_tokens: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub reasoning_tokens: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub total_tokens: u64,
    #[serde(with = "crate::serde_util::fraction")]
    #[ts(as = "f64")]
    #[schemars(with = "f64", range(min = 0.0, max = 1.0))]
    pub cache_hit_rate: f64,
    #[serde(with = "non_neg_f64")]
    #[ts(as = "f64")]
    #[schemars(with = "f64", range(min = 0.0))]
    pub estimated_cost_usd: f64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "non_neg_f64_opt"
    )]
    #[ts(as = "Option<f64>", optional)]
    #[schemars(with = "Option<f64>", range(min = 0.0))]
    pub reported_cost_usd: Option<f64>,
    #[serde(with = "non_neg_f64")]
    #[ts(as = "f64")]
    #[schemars(with = "f64", range(min = 0.0))]
    pub effective_cost_usd: f64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub priced_event_count: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub unpriced_event_count: u64,
}

/// Usage aggregated for a single provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageLedgerProviderRow {
    pub provider: UsageLedgerProvider,
    pub aggregate: UsageLedgerAggregate,
}

/// Usage aggregated for a single `(provider, model)` pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageLedgerModelRow {
    pub provider: UsageLedgerProvider,
    pub model: String,
    pub aggregate: UsageLedgerAggregate,
}

/// Usage aggregated for a single `(day, provider)` pair (`day` formatted `YYYY-MM-DD`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageLedgerDailyRow {
    pub day: String,
    pub provider: UsageLedgerProvider,
    pub aggregate: UsageLedgerAggregate,
}

/// Usage aggregated for a single `(provider, sessionId)` pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageLedgerSessionRow {
    pub provider: UsageLedgerProvider,
    pub session_id: String,
    pub models: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub first_seen: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_seen: Option<String>,
    pub aggregate: UsageLedgerAggregate,
}

/// Complete grouped Usage Ledger report for one time window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageLedgerBucket {
    pub window: UsageLedgerWindow,
    pub totals: UsageLedgerAggregate,
    pub by_provider: Vec<UsageLedgerProviderRow>,
    pub by_model: Vec<UsageLedgerModelRow>,
    pub by_day: Vec<UsageLedgerDailyRow>,
    pub by_session: Vec<UsageLedgerSessionRow>,
}

/// Multi-window Usage Ledger snapshot produced by the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageLedgerSnapshot {
    pub generated_at: String,
    pub today: UsageLedgerBucket,
    #[serde(rename = "week7d")]
    pub week_7d: UsageLedgerBucket,
    #[serde(rename = "month30d")]
    pub month_30d: UsageLedgerBucket,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "quarter90d"
    )]
    #[ts(optional)]
    pub quarter_90d: Option<UsageLedgerBucket>,
    pub all: UsageLedgerBucket,
}
