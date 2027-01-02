//! Persisted failure-streak circuit breaker, daily disabled owner-notice window, and periodic
//! overrun policy models for scheduled routines.

use serde::{Deserialize, Serialize};

use super::ScheduleError;

/// Consecutive routine failures required to auto-disable a scheduled task.
pub const FAILURE_STREAK_AUTO_DISABLE_THRESHOLD: u32 = 10;

/// Minimum interval between repeated owner notices while a routine stays auto-disabled (24 hours).
pub const DISABLED_OWNER_NOTICE_INTERVAL_MS: i64 = 24 * 60 * 60 * 1000;

/// Policy governing what happens when a periodic routine's next slot arrives while a prior run is
/// still in flight.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverrunPolicy {
    /// Drop the overlapping tick and emit structured skipped-run telemetry.
    #[default]
    SkipNextRun,
    /// Retain at most one pending catch-up firing to run right after the in-flight run finishes;
    /// additional overlapping ticks are skipped with structured telemetry.
    CoalesceOne,
}

impl OverrunPolicy {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SkipNextRun => "skip_next_run",
            Self::CoalesceOne => "coalesce_one",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, ScheduleError> {
        match raw {
            "skip_next_run" => Ok(Self::SkipNextRun),
            "coalesce_one" => Ok(Self::CoalesceOne),
            other => Err(ScheduleError::Internal(format!(
                "unknown overrun policy '{other}'"
            ))),
        }
    }
}

/// Structured telemetry describing the most recent skipped periodic overrun firing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverrunSkipRecord {
    pub skipped_at: String,
    pub skipped_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_for_ms: Option<i64>,
    pub policy: OverrunPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_firing_id: Option<String>,
    pub reason: String,
}

/// Persisted failure-streak and overrun-control state for one scheduled task.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoutineResilience {
    pub consecutive_failures: u32,
    pub auto_disabled_at_ms: Option<i64>,
    pub last_failure_notice_at_ms: Option<i64>,
    pub overrun_policy: OverrunPolicy,
    pub coalesced_pending_at_ms: Option<i64>,
    pub skipped_overrun_count: u64,
    pub last_overrun_skip: Option<OverrunSkipRecord>,
}

/// Outcome returned when a firing settles or fails in SQLite.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettlementOutcome {
    pub consecutive_failures: u32,
    pub auto_disabled: bool,
    pub coalesced_promoted: bool,
    pub is_webhook: bool,
}

/// Decision returned by [`super::ScheduleStore::record_overrun`] for an overlapping periodic tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverrunDecision {
    Skipped {
        count: u64,
        record: OverrunSkipRecord,
    },
    Coalesced {
        pending_at_ms: i64,
    },
    NotRunning,
}
