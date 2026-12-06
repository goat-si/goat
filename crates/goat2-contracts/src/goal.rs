//! A provider's native thread goal as the card shows it (Codex thread goals; GOAT 1
//! `OrchestrationV2ProviderGoal`, packages/contracts/src/orchestrationV2.ts:931-950 @ 916b5ccc1b2).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A provider's native thread goal, projected from the thread log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderGoal {
    pub objective: String,
    pub status: ProviderGoalStatus,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "u64")]
    pub tokens_used: Option<u64>,
    #[serde(
        default,
        deserialize_with = "goal_budget::deserialize",
        serialize_with = "goal_budget::serialize",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, type = "number | null")]
    #[schemars(with = "Option<u64>")]
    pub token_budget: Option<Option<u64>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "u64")]
    pub time_used_seconds: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "u64")]
    pub checks: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_check: Option<String>,
}

mod goal_budget {
    use serde::{Deserializer, Serializer};
    pub fn serialize<S: Serializer>(
        value: &Option<Option<u64>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        crate::serde_util::safe_u64_opt::serialize(value.as_ref().unwrap_or(&None), serializer)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Option<u64>>, D::Error> {
        crate::serde_util::safe_u64_opt::deserialize(deserializer).map(Some)
    }
}

crate::open_enum! {
    pub enum ProviderGoalStatus {
        Active => "active",
        Paused => "paused",
        Blocked => "blocked",
        UsageLimited => "usage_limited",
        BudgetLimited => "budget_limited",
        Complete => "complete",
    }
}

/// Non-chat 1-click thread goal control action (ChatGPT.app parity: `thread/goal/set` and
/// `thread/goal/clear` without injecting chat messages).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GoalControlAction {
    Resume,
    Pause,
    Clear,
}

/// Result of `goal_control`: the updated native thread goal (when still present) and whether a
/// clear removed an existing goal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoalControlResult {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProviderGoal")]
    pub goal: Option<ProviderGoal>,
    pub cleared: bool,
}
