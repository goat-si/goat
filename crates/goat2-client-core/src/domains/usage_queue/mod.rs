//! Usage, quota, fleet, and widget projection types (`MIG-15`) + closed-schema wire frame
//! builders for Thread Worktree/Goal/Queue (`PAR-07`), Live Subscriptions (`PAR-11`), and
//! Git/Workspace/VCS/Memory (`PAR-13` + `PAR-08`).
//!
//! All numeric fields exposed across UniFFI boundaries use signed integers (`i64`/`i32`) or `f64`
//! to comply with the Arch-Audit-5 §2.2 ABI diet rule.

pub mod time;
pub mod usage_fleet;
pub mod usage_ledger;
pub mod usage_series;
pub mod usage_types;
pub mod usage_widget;
pub mod wire_common;
mod wire_repo_url;
pub mod wire_subscriptions;
pub mod wire_thread_queue;
mod wire_thread_queue_types;
pub mod wire_vcs_memory;
mod wire_vcs_memory_types;

#[cfg(test)]
mod tests_usage;
#[cfg(test)]
mod tests_wire;
#[cfg(test)]
mod tests_wire_negative;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use time::{
    ResetCountdown, UtcOffsetSpan, ZoneOffsets, calculate_reset_countdown, format_duration_ms,
    format_quota_reset_suffix, format_widget_timestamp_utc, format_widget_timestamp_with_offset,
    parse_rfc3339_epoch_ms, parse_ymd_to_epoch_days,
};
pub use usage_fleet::aggregate_fleet_usage;
pub use usage_ledger::{USAGE_ALL_TIME_SINCE_DAY, project_usage_environment_ledger};
pub use usage_series::{UsageMetric, UsageRange, project_usage_series, usage_range_days};
pub use usage_types::{
    FleetUsageAggregation, UsageBucket, UsageEnvironmentSummary, UsageFleetCloudRun,
    UsageFleetMachine, UsageFleetOverview, UsageFleetThread, UsageFleetThreadState,
    UsageLimitAccount, UsageLimitStatus, UsageLimitWindow, UsageLimitWindowKind, UsageModelRow,
    UsageProviderAmount, UsageProviderKind, UsageQueueEnvelope, UsageResetCredits, UsageTotals,
    WidgetAccount, WidgetProviderState, WidgetSnapshot, WidgetWindow,
};
pub use usage_widget::{
    DEFAULT_MAX_WINDOWS_PER_PROVIDER, LOW_REMAINING_THRESHOLD, SNAPSHOT_MAX_AGE_MS, WidgetClock,
    project_widget_summary, project_widget_summary_with_clock, project_widget_summary_with_offset,
    sanitize_widget_deep_link,
};
pub use wire_common::{WireFrameOutput, WireMachineRef};
pub use wire_subscriptions::{SUPPORTED_SUBSCRIPTION_FRAME_TYPES, build_subscription_frame};
pub use wire_thread_queue::{SUPPORTED_THREAD_QUEUE_FRAME_TYPES, build_thread_queue_frame};
pub use wire_vcs_memory::{SUPPORTED_VCS_MEMORY_FRAME_TYPES, build_vcs_memory_frame};

/// Canonical version tag stamped on every JSON envelope emitted by `usage_queue`.
pub const USAGE_QUEUE_SCHEMA_VERSION: i32 = 1;

/// Unified error type for `usage_queue` projections and wire frame builders.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
pub enum UsageQueueError {
    #[error("invalid input for `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("invalid json payload: {reason}")]
    InvalidJson { reason: String },
    #[error("invalid timestamp `{value}`: {reason}")]
    InvalidTimestamp { value: String, reason: String },
    #[error("unsupported wire frame type `{frame_type}`")]
    UnsupportedFrameType { frame_type: String },
    #[error("contract validation failed for `{frame_type}`: {reason}")]
    ContractViolation { frame_type: String, reason: String },
}

impl UsageQueueError {
    pub(crate) fn invalid_input(field: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::InvalidInput {
            field: field.into(),
            reason: reason.into(),
        }
    }

    pub(crate) fn invalid_json(reason: impl Into<String>) -> Self {
        Self::InvalidJson {
            reason: reason.into(),
        }
    }
}

/// Returns all 41 wire frame types supported by `build_client_frame` in canonical order.
pub fn supported_wire_frame_types() -> Vec<&'static str> {
    let mut out = Vec::with_capacity(
        SUPPORTED_THREAD_QUEUE_FRAME_TYPES.len()
            + SUPPORTED_SUBSCRIPTION_FRAME_TYPES.len()
            + SUPPORTED_VCS_MEMORY_FRAME_TYPES.len(),
    );
    out.extend_from_slice(SUPPORTED_THREAD_QUEUE_FRAME_TYPES);
    out.extend_from_slice(SUPPORTED_SUBSCRIPTION_FRAME_TYPES);
    out.extend_from_slice(SUPPORTED_VCS_MEMORY_FRAME_TYPES);
    out
}

/// Unified closed-schema builder dispatching across all 41 supported `ClientFrame` types.
pub fn build_client_frame(
    frame_type: &str,
    params_json: &str,
) -> Result<WireFrameOutput, UsageQueueError> {
    let normalized = frame_type.trim();
    if SUPPORTED_THREAD_QUEUE_FRAME_TYPES.contains(&normalized) {
        return build_thread_queue_frame(normalized, params_json);
    }
    if SUPPORTED_SUBSCRIPTION_FRAME_TYPES.contains(&normalized) {
        return build_subscription_frame(normalized, params_json);
    }
    if SUPPORTED_VCS_MEMORY_FRAME_TYPES.contains(&normalized) {
        return build_vcs_memory_frame(normalized, params_json);
    }
    Err(UsageQueueError::UnsupportedFrameType {
        frame_type: normalized.to_owned(),
    })
}

/// Stateful multi-environment coordinator backing `UsageAndQueueOpsHandle`.
#[derive(Debug, Default, Clone)]
pub struct UsageAndQueueOps {
    environments: BTreeMap<String, UsageEnvironmentSummary>,
}

impl UsageAndQueueOps {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn schema_version(&self) -> i32 {
        USAGE_QUEUE_SCHEMA_VERSION
    }

    pub fn tracked_environment_count(&self) -> i32 {
        i32::try_from(self.environments.len()).unwrap_or(i32::MAX)
    }

    #[allow(clippy::too_many_arguments)] // reason: mirrors iOS/Android ledger projection inputs without extra FFI wrapper structs
    pub fn record_environment_usage(
        &mut self,
        environment_id: &str,
        label: &str,
        raw_ledger_json: &str,
        since_day: &str,
        until_day: &str,
        now_epoch_ms: i64,
        fallback_limits_json: Option<&str>,
    ) -> Result<UsageEnvironmentSummary, UsageQueueError> {
        let summary = project_usage_environment_ledger(
            environment_id,
            label,
            raw_ledger_json,
            since_day,
            until_day,
            now_epoch_ms,
            fallback_limits_json,
        )?;
        self.environments
            .insert(summary.environment_id.clone(), summary.clone());
        Ok(summary)
    }

    pub fn remove_environment_usage(&mut self, environment_id: &str) -> bool {
        self.environments.remove(environment_id.trim()).is_some()
    }

    pub fn environments(&self) -> Vec<UsageEnvironmentSummary> {
        self.environments.values().cloned().collect()
    }

    pub fn aggregate_fleet_usage(
        &self,
        overview: Option<&UsageFleetOverview>,
        now_epoch_ms: i64,
    ) -> FleetUsageAggregation {
        let envs = self.environments();
        aggregate_fleet_usage(&envs, overview, now_epoch_ms)
    }

    pub fn project_widget_summary(
        &self,
        now_epoch_ms: i64,
        deep_link_url: &str,
        max_windows_per_provider: i32,
        include_account_breakdown: bool,
        tz_offset_minutes: Option<i32>,
    ) -> WidgetSnapshot {
        let envs = self.environments();
        project_widget_summary_with_offset(
            &envs,
            now_epoch_ms,
            deep_link_url,
            max_windows_per_provider,
            include_account_breakdown,
            tz_offset_minutes,
        )
    }

    pub fn project_widget_summary_in_zone(
        &self,
        now_epoch_ms: i64,
        deep_link_url: &str,
        max_windows_per_provider: i32,
        include_account_breakdown: bool,
        zone: &ZoneOffsets,
    ) -> WidgetSnapshot {
        project_widget_summary_with_clock(
            &self.environments(),
            now_epoch_ms,
            deep_link_url,
            max_windows_per_provider,
            include_account_breakdown,
            WidgetClock::Zone(zone),
        )
    }
}
