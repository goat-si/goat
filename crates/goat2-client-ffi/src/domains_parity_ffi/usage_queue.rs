//! UniFFI megazord seam for `MIG-15` + `PAR-07` + `PAR-11` + `PAR-13` (+ `PAR-08` VCS/Memory).
//!
//! Strictly follows the Arch-Audit-5 §2.2 ABI diet rule:
//! - ZERO unsigned `u64`/`u32` types on any exported record, enum, handle method, or function.
//! - Compact versioned JSON envelopes (`schema_version: 1`) on `UsageAndQueueOpsHandle` and pure
//!   functions.
//! - Every generated wire frame is validated against real `goat2_contracts::ClientFrame` before
//!   returning to Swift/Kotlin.

use std::sync::{Arc, Mutex};

use goat2_client_core::domains::usage_queue::{
    ResetCountdown, USAGE_QUEUE_SCHEMA_VERSION, UsageAndQueueOps, UsageEnvironmentSummary,
    UsageFleetOverview, UsageProviderKind, UsageQueueEnvelope, UsageQueueError, WireFrameOutput,
    aggregate_fleet_usage, build_client_frame, build_subscription_frame, build_thread_queue_frame,
    build_vcs_memory_frame, calculate_reset_countdown, project_usage_environment_ledger,
    project_widget_summary_with_offset, sanitize_widget_deep_link, supported_wire_frame_types,
};
use goat2_contracts::ClientFrame;
use serde::Serialize;

/// Redacted error surface for usage projections and closed-schema wire frame builders.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiUsageQueueError {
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
    #[error("usage_queue state lock poisoned")]
    LockPoisoned,
}

impl From<UsageQueueError> for FfiUsageQueueError {
    fn from(err: UsageQueueError) -> Self {
        match err {
            UsageQueueError::InvalidInput { field, reason } => Self::InvalidInput { field, reason },
            UsageQueueError::InvalidJson { reason } => Self::InvalidJson { reason },
            UsageQueueError::InvalidTimestamp { value, reason } => {
                Self::InvalidTimestamp { value, reason }
            }
            UsageQueueError::UnsupportedFrameType { frame_type } => {
                Self::UnsupportedFrameType { frame_type }
            }
            UsageQueueError::ContractViolation { frame_type, reason } => {
                Self::ContractViolation { frame_type, reason }
            }
        }
    }
}

/// Compact versioned JSON envelope (`schema_version: 1`) returned across UniFFI.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiUsageQueueEnvelope {
    pub schema_version: i32,
    pub kind: String,
    pub payload_json: String,
}

/// Monotonic/clock-skew-safe quota reset countdown projection.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiUsageResetCountdown {
    pub delay_ms: i64,
    pub is_expired: bool,
    pub duration_label: String,
    pub quota_reset_suffix: String,
    pub even_pace_remaining_pct: Option<i32>,
}

impl From<ResetCountdown> for FfiUsageResetCountdown {
    fn from(v: ResetCountdown) -> Self {
        Self {
            delay_ms: v.delay_ms,
            is_expired: v.is_expired,
            duration_label: v.duration_label,
            quota_reset_suffix: v.quota_reset_suffix,
            even_pace_remaining_pct: v.even_pace_remaining_pct,
        }
    }
}

/// Validated `ClientFrame` JSON output envelope.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWireFrameBuildResult {
    pub schema_version: i32,
    pub frame_type: String,
    pub frame_json: String,
}

fn wrap_envelope<T: Serialize>(
    kind: &str,
    data: T,
) -> Result<FfiUsageQueueEnvelope, FfiUsageQueueError> {
    let envelope = UsageQueueEnvelope {
        schema_version: USAGE_QUEUE_SCHEMA_VERSION,
        kind: kind.to_owned(),
        data,
    };
    let payload_json =
        serde_json::to_string(&envelope).map_err(|err| FfiUsageQueueError::InvalidJson {
            reason: err.to_string(),
        })?;
    Ok(FfiUsageQueueEnvelope {
        schema_version: USAGE_QUEUE_SCHEMA_VERSION,
        kind: kind.to_owned(),
        payload_json,
    })
}

fn verify_and_convert_wire_frame(
    built: WireFrameOutput,
) -> Result<FfiWireFrameBuildResult, FfiUsageQueueError> {
    serde_json::from_str::<ClientFrame>(&built.frame_json).map_err(|err| {
        FfiUsageQueueError::ContractViolation {
            frame_type: built.frame_type.clone(),
            reason: err.to_string(),
        }
    })?;
    Ok(FfiWireFrameBuildResult {
        schema_version: built.schema_version,
        frame_type: built.frame_type,
        frame_json: built.frame_json,
    })
}

fn parse_optional_fleet_overview(
    raw: Option<&str>,
) -> Result<Option<UsageFleetOverview>, FfiUsageQueueError> {
    match raw {
        Some(text) if !text.trim().is_empty() => serde_json::from_str::<UsageFleetOverview>(text)
            .map(Some)
            .map_err(|err| FfiUsageQueueError::InvalidJson {
                reason: err.to_string(),
            }),
        _ => Ok(None),
    }
}

/// Stateful UniFFI object coordinating multi-environment usage/widget projections and closed-schema
/// wire frame builders (`MIG-15`, `PAR-07`, `PAR-11`, `PAR-13`, `PAR-08`).
#[derive(uniffi::Object)]
pub struct UsageAndQueueOpsHandle {
    inner: Mutex<UsageAndQueueOps>,
}

#[uniffi::export]
impl UsageAndQueueOpsHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(UsageAndQueueOps::new()),
        })
    }

    pub fn schema_version(&self) -> i32 {
        USAGE_QUEUE_SCHEMA_VERSION
    }

    pub fn tracked_environment_count(&self) -> Result<i32, FfiUsageQueueError> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| FfiUsageQueueError::LockPoisoned)?;
        Ok(guard.tracked_environment_count())
    }

    #[allow(clippy::too_many_arguments)] // reason: flat UniFFI method avoids extra single-use input Record structs
    pub fn record_environment_usage_json(
        &self,
        environment_id: String,
        label: String,
        raw_ledger_json: String,
        since_day: String,
        until_day: String,
        now_epoch_ms: i64,
        fallback_limits_json: Option<String>,
    ) -> Result<FfiUsageQueueEnvelope, FfiUsageQueueError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| FfiUsageQueueError::LockPoisoned)?;
        let summary = guard.record_environment_usage(
            &environment_id,
            &label,
            &raw_ledger_json,
            &since_day,
            &until_day,
            now_epoch_ms,
            fallback_limits_json.as_deref(),
        )?;
        wrap_envelope("usage_environment_summary", summary)
    }

    pub fn remove_environment_usage(
        &self,
        environment_id: String,
    ) -> Result<bool, FfiUsageQueueError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| FfiUsageQueueError::LockPoisoned)?;
        Ok(guard.remove_environment_usage(&environment_id))
    }

    pub fn fleet_usage_summary_json(
        &self,
        fleet_overview_json: Option<String>,
        now_epoch_ms: i64,
    ) -> Result<FfiUsageQueueEnvelope, FfiUsageQueueError> {
        let overview = parse_optional_fleet_overview(fleet_overview_json.as_deref())?;
        let guard = self
            .inner
            .lock()
            .map_err(|_| FfiUsageQueueError::LockPoisoned)?;
        let fleet = guard.aggregate_fleet_usage(overview.as_ref(), now_epoch_ms);
        wrap_envelope("fleet_usage_summary", fleet)
    }

    pub fn widget_summary_json(
        &self,
        now_epoch_ms: i64,
        deep_link_url: String,
        max_windows_per_provider: i32,
        include_account_breakdown: bool,
        tz_offset_minutes: Option<i32>,
    ) -> Result<FfiUsageQueueEnvelope, FfiUsageQueueError> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| FfiUsageQueueError::LockPoisoned)?;
        let widget = guard.project_widget_summary(
            now_epoch_ms,
            &deep_link_url,
            max_windows_per_provider,
            include_account_breakdown,
            tz_offset_minutes,
        );
        wrap_envelope("widget_usage_summary", widget)
    }

    pub fn build_thread_queue_frame_json(
        &self,
        frame_type: String,
        params_json: String,
    ) -> Result<FfiWireFrameBuildResult, FfiUsageQueueError> {
        let built = build_thread_queue_frame(&frame_type, &params_json)?;
        verify_and_convert_wire_frame(built)
    }

    pub fn build_subscription_frame_json(
        &self,
        frame_type: String,
        params_json: String,
    ) -> Result<FfiWireFrameBuildResult, FfiUsageQueueError> {
        let built = build_subscription_frame(&frame_type, &params_json)?;
        verify_and_convert_wire_frame(built)
    }

    pub fn build_vcs_memory_frame_json(
        &self,
        frame_type: String,
        params_json: String,
    ) -> Result<FfiWireFrameBuildResult, FfiUsageQueueError> {
        let built = build_vcs_memory_frame(&frame_type, &params_json)?;
        verify_and_convert_wire_frame(built)
    }

    pub fn build_client_frame_json(
        &self,
        frame_type: String,
        params_json: String,
    ) -> Result<FfiWireFrameBuildResult, FfiUsageQueueError> {
        let built = build_client_frame(&frame_type, &params_json)?;
        verify_and_convert_wire_frame(built)
    }

    pub fn supported_wire_frame_types(&self) -> Vec<String> {
        supported_wire_frame_types()
            .into_iter()
            .map(ToOwned::to_owned)
            .collect()
    }
}

/// Returns the canonical `usage_queue` envelope schema version (`1`).
#[uniffi::export]
pub fn usage_queue_schema_version() -> i32 {
    USAGE_QUEUE_SCHEMA_VERSION
}

/// Normalizes any iOS/Android provider alias into its canonical wire ID (`codex`, `claude`, ...).
#[uniffi::export]
pub fn usage_normalize_provider_kind(raw: String) -> Option<String> {
    UsageProviderKind::parse_alias(&raw).map(|p| p.id().to_owned())
}

/// Computes a monotonic/clock-skew-safe quota reset countdown from RFC3339 or epoch-ms input.
#[uniffi::export]
pub fn usage_calculate_reset_countdown(
    resets_at_rfc3339: Option<String>,
    resets_at_epoch_ms: Option<i64>,
    now_epoch_ms: i64,
    observed_at_epoch_ms: Option<i64>,
    window_duration_mins: Option<i32>,
) -> Result<FfiUsageResetCountdown, FfiUsageQueueError> {
    let cd = calculate_reset_countdown(
        resets_at_rfc3339.as_deref(),
        resets_at_epoch_ms,
        now_epoch_ms,
        observed_at_epoch_ms,
        window_duration_mins,
    )?;
    Ok(cd.into())
}

/// Sanitizes a subscription usage widget deep-link URL.
#[uniffi::export]
pub fn usage_sanitize_widget_deep_link(url: String) -> String {
    sanitize_widget_deep_link(&url)
}

/// Pure function projecting a single environment's raw `query_usage` JSON into a versioned envelope.
#[uniffi::export]
#[allow(clippy::too_many_arguments)] // reason: mirrors pure mobile projection inputs without extra FFI input record
pub fn usage_project_ledger_json(
    environment_id: String,
    label: String,
    raw_ledger_json: String,
    since_day: String,
    until_day: String,
    now_epoch_ms: i64,
    fallback_limits_json: Option<String>,
) -> Result<FfiUsageQueueEnvelope, FfiUsageQueueError> {
    let summary = project_usage_environment_ledger(
        &environment_id,
        &label,
        &raw_ledger_json,
        &since_day,
        &until_day,
        now_epoch_ms,
        fallback_limits_json.as_deref(),
    )?;
    wrap_envelope("usage_environment_summary", summary)
}

/// Pure function aggregating fleet usage across a JSON array of `UsageEnvironmentSummary` items.
#[uniffi::export]
pub fn usage_aggregate_fleet_json(
    environments_json: String,
    fleet_overview_json: Option<String>,
    now_epoch_ms: i64,
) -> Result<FfiUsageQueueEnvelope, FfiUsageQueueError> {
    let environments: Vec<UsageEnvironmentSummary> = serde_json::from_str(&environments_json)
        .map_err(|err| FfiUsageQueueError::InvalidJson {
            reason: err.to_string(),
        })?;
    let overview = parse_optional_fleet_overview(fleet_overview_json.as_deref())?;
    let fleet = aggregate_fleet_usage(&environments, overview.as_ref(), now_epoch_ms);
    wrap_envelope("fleet_usage_summary", fleet)
}

/// Pure function projecting a home-screen widget snapshot from a JSON array of environments.
#[uniffi::export]
pub fn usage_project_widget_summary_json(
    environments_json: String,
    now_epoch_ms: i64,
    deep_link_url: String,
    max_windows_per_provider: i32,
    include_account_breakdown: bool,
    tz_offset_minutes: Option<i32>,
) -> Result<FfiUsageQueueEnvelope, FfiUsageQueueError> {
    let environments: Vec<UsageEnvironmentSummary> = serde_json::from_str(&environments_json)
        .map_err(|err| FfiUsageQueueError::InvalidJson {
            reason: err.to_string(),
        })?;
    let widget = project_widget_summary_with_offset(
        &environments,
        now_epoch_ms,
        &deep_link_url,
        max_windows_per_provider,
        include_account_breakdown,
        tz_offset_minutes,
    );
    wrap_envelope("widget_usage_summary", widget)
}

/// Pure function building and validating any of the 41 supported `ClientFrame` JSON payloads.
#[uniffi::export]
pub fn usage_queue_build_wire_frame_json(
    frame_type: String,
    params_json: String,
) -> Result<FfiWireFrameBuildResult, FfiUsageQueueError> {
    let built = build_client_frame(&frame_type, &params_json)?;
    verify_and_convert_wire_frame(built)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn handle_records_usage_and_emits_versioned_fleet_and_widget_envelopes() {
        let handle = UsageAndQueueOpsHandle::new();
        assert_eq!(handle.schema_version(), 1);
        assert_eq!(usage_queue_schema_version(), 1);
        assert_eq!(
            usage_normalize_provider_kind("claudeAgent".to_owned()),
            Some("claude".to_owned())
        );

        let now_ms: i64 = 1_797_768_000_000; // 2026-12-20T12:00:00Z
        let raw_ledger = json!({
            "today": {
                "totals": { "totalTokens": 42000, "effectiveCostUsd": 0.95, "eventCount": 4 },
                "byProvider": [{ "provider": "openai", "aggregate": { "totalTokens": 42000, "effectiveCostUsd": 0.95 } }]
            },
            "limits": [{
                "accountKey": "codex-main",
                "provider": "codex",
                "name": "Main",
                "status": "ready",
                "checkedAt": "2026-12-20T11:58:00Z",
                "windows": [{
                    "id": "5h",
                    "label": "5-hour",
                    "kind": "session",
                    "usedPercent": 25.0,
                    "resetsAt": "2026-12-20T15:00:00Z",
                    "observedAt": "2026-12-20T11:58:00Z"
                }]
            }]
        })
        .to_string();

        let rec = handle
            .record_environment_usage_json(
                "env-1".to_owned(),
                "Mac Studio".to_owned(),
                raw_ledger,
                "2026-12-20".to_owned(),
                "2026-12-20".to_owned(),
                now_ms,
                None,
            )
            .expect("record usage");
        assert_eq!(rec.schema_version, 1);
        assert_eq!(rec.kind, "usage_environment_summary");
        let parsed: Value = serde_json::from_str(&rec.payload_json).expect("valid json");
        assert_eq!(parsed["schemaVersion"], 1);
        assert_eq!(parsed["data"]["totals"]["totalTokens"], 42000);
        assert_eq!(handle.tracked_environment_count().expect("count"), 1);

        let fleet = handle
            .fleet_usage_summary_json(None, now_ms)
            .expect("fleet");
        assert_eq!(fleet.schema_version, 1);
        assert_eq!(fleet.kind, "fleet_usage_summary");
        let fleet_val: Value = serde_json::from_str(&fleet.payload_json).expect("fleet json");
        assert_eq!(fleet_val["data"]["environmentCount"], 1);
        assert_eq!(fleet_val["data"]["totals"]["totalTokens"], 42000);

        let widget = handle
            .widget_summary_json(
                now_ms,
                "goat2://settings/usage?tab=limits".to_owned(),
                6,
                true,
                Some(540), // KST (+09:00)
            )
            .expect("widget");
        assert_eq!(widget.schema_version, 1);
        assert_eq!(widget.kind, "widget_usage_summary");
        let widget_val: Value = serde_json::from_str(&widget.payload_json).expect("widget json");
        assert_eq!(
            widget_val["data"]["url"],
            "goat2://settings/usage?tab=limits"
        );
        assert_eq!(
            widget_val["data"]["providers"][0]["windows"][0]["remaining"],
            75
        );
        assert_eq!(
            widget_val["data"]["providers"][0]["windows"][0]["resetsAtEpochMs"],
            1_797_778_800_000_i64
        );
        assert_eq!(
            widget_val["data"]["providers"][0]["windows"][0]["isUpcomingReset"],
            true
        );
        assert_eq!(
            widget_val["data"]["providers"][0]["windows"][0]["reset"],
            "Next reset Dec 21, 12:00 AM"
        );

        assert!(
            handle
                .remove_environment_usage("env-1".to_owned())
                .expect("remove")
        );
        assert_eq!(handle.tracked_environment_count().expect("count 0"), 0);
    }

    #[test]
    fn ffi_pure_countdown_and_wire_builders_validate_against_real_client_frame() {
        let now_ms: i64 = 1_797_768_000_000;
        let cd = usage_calculate_reset_countdown(
            Some("2026-12-20T14:30:00Z".to_owned()),
            None,
            now_ms,
            Some(now_ms),
            Some(300),
        )
        .expect("countdown");
        assert!(!cd.is_expired);
        assert_eq!(cd.duration_label, "2h 30m");
        assert_eq!(cd.quota_reset_suffix, "↻ 2h 30m");
        assert_eq!(cd.even_pace_remaining_pct, Some(50));

        let handle = UsageAndQueueOpsHandle::new();
        assert_eq!(handle.supported_wire_frame_types().len(), 41);

        let goal = handle
            .build_thread_queue_frame_json(
                "goal_control".to_owned(),
                json!({
                    "reqId": "r1",
                    "clientRequestId": "c1",
                    "threadId": "thr-1",
                    "action": "pause"
                })
                .to_string(),
            )
            .expect("goal_control");
        assert!(matches!(
            serde_json::from_str::<ClientFrame>(&goal.frame_json).expect("valid"),
            ClientFrame::GoalControl { .. }
        ));

        let sub = handle
            .build_subscription_frame_json(
                "subscribe_fleet_usage".to_owned(),
                json!({ "subId": "sub-1" }).to_string(),
            )
            .expect("subscribe_fleet_usage");
        assert!(matches!(
            serde_json::from_str::<ClientFrame>(&sub.frame_json).expect("valid"),
            ClientFrame::SubscribeFleetUsage { .. }
        ));

        let mem = handle
            .build_vcs_memory_frame_json(
                "memory_search".to_owned(),
                json!({
                    "reqId": "r2",
                    "clientRequestId": "c2",
                    "query": "ABI diet",
                    "scope": "project",
                    "limit": 10
                })
                .to_string(),
            )
            .expect("memory_search");
        assert!(matches!(
            serde_json::from_str::<ClientFrame>(&mem.frame_json).expect("valid"),
            ClientFrame::MemorySearch { .. }
        ));

        let via_pure = usage_queue_build_wire_frame_json(
            "restore_thread_workspace".to_owned(),
            json!({
                "reqId": "r3",
                "clientRequestId": "c3",
                "threadId": "thr-1",
                "mode": "fresh"
            })
            .to_string(),
        )
        .expect("restore_thread_workspace");
        assert!(matches!(
            serde_json::from_str::<ClientFrame>(&via_pure.frame_json).expect("valid"),
            ClientFrame::RestoreThreadWorkspace { .. }
        ));

        assert_eq!(
            usage_sanitize_widget_deep_link("goat2://settings/usage".to_owned()),
            "goat2://settings/usage"
        );
        assert_eq!(
            usage_sanitize_widget_deep_link("javascript:alert(1)".to_owned()),
            ""
        );
    }

    #[test]
    fn ffi_pure_ledger_fleet_and_widget_functions_roundtrip_and_reject_invalid_frames() {
        let now_ms: i64 = 1_797_768_000_000;
        let ledger_env = usage_project_ledger_json(
            "env-pure".to_owned(),
            "Pure Host".to_owned(),
            json!({
                "today": {
                    "totals": { "totalTokens": 12000, "effectiveCostUsd": 0.25, "eventCount": 2 },
                    "byProvider": [{ "provider": "anthropic", "aggregate": { "totalTokens": 12000, "effectiveCostUsd": 0.25 } }]
                },
                "limits": [{
                    "accountKey": "claude-pure",
                    "provider": "claude",
                    "name": "Pure Claude",
                    "status": "ready",
                    "checkedAt": "2026-12-20T11:59:00Z",
                    "windows": [{
                        "id": "5h",
                        "label": "5-hour",
                        "kind": "session",
                        "usedPercent": 92.0,
                        "resetsAt": "2026-12-20T13:00:00Z",
                        "observedAt": "2026-12-20T11:59:00Z"
                    }]
                }]
            })
            .to_string(),
            "2026-12-20".to_owned(),
            "2026-12-20".to_owned(),
            now_ms,
            None,
        )
        .expect("pure ledger");
        assert_eq!(ledger_env.schema_version, 1);
        let parsed_ledger: Value = serde_json::from_str(&ledger_env.payload_json).expect("json");
        let envs_json = serde_json::to_string(&vec![parsed_ledger["data"].clone()]).expect("vec");

        let fleet_env =
            usage_aggregate_fleet_json(envs_json.clone(), None, now_ms).expect("pure fleet");
        let fleet_val: Value = serde_json::from_str(&fleet_env.payload_json).expect("fleet json");
        assert_eq!(fleet_val["data"]["totals"]["totalTokens"], 12000);

        let widget_env = usage_project_widget_summary_json(
            envs_json,
            now_ms,
            "goat2-dev://settings/usage".to_owned(),
            6,
            true,
            None,
        )
        .expect("pure widget");
        let widget_val: Value =
            serde_json::from_str(&widget_env.payload_json).expect("widget json");
        assert_eq!(widget_val["data"]["providers"][0]["name"], "Claude");
        assert_eq!(
            widget_val["data"]["providers"][0]["windows"][0]["isLowRemaining"],
            true
        );

        let handle = UsageAndQueueOpsHandle::new();
        assert!(matches!(
            handle.build_client_frame_json("unknown_frame".to_owned(), "{}".to_owned()),
            Err(FfiUsageQueueError::UnsupportedFrameType { .. })
        ));
    }
}
