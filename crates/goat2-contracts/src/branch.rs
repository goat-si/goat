//! In-thread conversation rewind and turn branching (`< 1/2 >`).
//!
//! `goat.jsonl` stays strictly append-only. Rewinding before a turn or switching between sibling
//! branches appends a compact `branch.switched` event (`v = BRANCH_LINE_VERSION`), and
//! `Fold::branch_state` carries O(1) active-head and pending-carryover metadata.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::card::EngineRef;
use crate::ids::{InputId, RunId, ThreadId};

/// How the provider engine session resumes after a `branch.switched` event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BranchExecutionMode {
    /// Track A: provider natively forked/rewound to the parent turn (`engineRef` holds the new
    /// native session).
    NativeFork,
    /// Track A/B: switched back to an existing branch leaf whose proven native `engineRef` is
    /// still valid for the current provider instance.
    NativeResume,
    /// Track B: universal fallback; next eligible turn starts a fresh provider session seeded
    /// with the redacted active-branch prefix transcript up to `activeHeadRunId`.
    #[default]
    ContextCarryover,
    /// Rewound before Turn 1 (`activeHeadRunId` is null); next turn starts a clean fresh session
    /// with no prior transcript.
    FreshRoot,
}

/// Durable Track B carryover intent stored inside [BranchFoldState].
///
/// Cleared only when an ordinary turn delivery confirms the carryover reached the engine, or when
/// superseded by `session.cleared`, `provider.switched`, or a newer `branch.switched`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PendingBranchCarryover {
    /// Sequence number of the `branch.switched` line that requested this carryover.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub branch_seq: u64,
    /// Active branch head run id whose active-branch prefix must be injected into the next fresh
    /// provider session.
    pub target_head_run_id: RunId,
}

/// O(1) branching fold state persisted on [crate::Fold] once a thread has branched.
///
/// Absent on linear threads so linear logs and `card.json` files stay byte-for-byte at v1.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BranchFoldState {
    /// Active branch head run (`None` when rewound before Turn 1).
    pub active_head_run_id: Option<RunId>,
    /// Pending Track B prefix carryover waiting for confirmed delivery on the next ordinary turn.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "PendingBranchCarryover")]
    pub pending_carryover: Option<PendingBranchCarryover>,
    /// Monotonic count of `branch.switched` events applied in this thread.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub switch_count: u64,
}

/// `branch.switched`: moves the thread's active conversation head to an earlier parent turn
/// (rewind/edit) or another existing branch leaf (`< 1/2 >`), without truncating `goat.jsonl`.
/// Written at [crate::limits::BRANCH_LINE_VERSION].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BranchSwitched {
    /// Active branch head after this switch (`None` = rewound before Turn 1).
    pub active_head_run_id: Option<RunId>,
    /// Active branch head immediately before this switch, when one existed.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "RunId")]
    pub previous_head_run_id: Option<RunId>,
    /// When rewinding before a specific turn to edit or retry it, the replaced turn's run id.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "RunId")]
    pub rewound_before_run_id: Option<RunId>,
    pub execution_mode: BranchExecutionMode,
    /// Native provider session bound to the target branch (`Some` for `native_fork` or
    /// `native_resume`; `None` for `context_carryover` or `fresh_root`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "EngineRef")]
    pub engine_ref: Option<EngineRef>,
    /// Checkpoint turn number restored atomically alongside this rewind, if requested.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "u32")]
    pub restored_checkpoint_turn: Option<u32>,
}

/// Result of `rewind_branch` and `switch_branch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BranchSwitchedResult {
    pub thread_id: ThreadId,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub seq: u64,
    pub active_head_run_id: Option<RunId>,
    pub execution_mode: BranchExecutionMode,
    /// False when the requested target branch was already active (idempotent no-op).
    pub switched: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub restored_checkpoint_turn: Option<u32>,
    /// Accepted input id when `rewind_branch` also submitted an edited prompt (`newText`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub input_id: Option<InputId>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CardFile, Checkpoint, HandoffStrategy, LogEvent, LogLine, ModelSelection,
        ProviderInstanceId,
        limits::{
            BRANCH_LINE_VERSION, CARD_FILE_BRANCH_VERSION, GOAL_LINE_VERSION,
            PROVIDER_SWITCHED_LINE_VERSION,
        },
    };

    #[test]
    fn branch_switched_round_trips_and_omits_optional_fields() {
        let ev = BranchSwitched {
            active_head_run_id: Some(RunId::new("run_1")),
            previous_head_run_id: Some(RunId::new("run_3")),
            rewound_before_run_id: Some(RunId::new("run_2")),
            execution_mode: BranchExecutionMode::ContextCarryover,
            engine_ref: None,
            restored_checkpoint_turn: None,
        };
        let line = LogLine::new(
            23,
            "2026-12-16T00:00:00Z",
            LogEvent::BranchSwitched(Box::new(ev)),
        );
        assert_eq!(line.v, BRANCH_LINE_VERSION);
        let json = serde_json::to_value(&line).unwrap();
        assert_eq!(json["type"], "branch.switched");
        assert_eq!(json["v"], BRANCH_LINE_VERSION);
        assert!(json.get("engineRef").is_none());
        assert!(json.get("restoredCheckpointTurn").is_none());
        let decoded: LogLine = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, line);
    }

    #[test]
    fn branch_fence_wins_over_goal_and_handoff_versions() {
        let mut file: CardFile =
            serde_json::from_str(include_str!("../tests/fixtures/card_file/example.json")).unwrap();
        file.card.goal = Some(crate::ProviderGoal {
            objective: "keep going".into(),
            status: crate::ProviderGoalStatus::Active,
            tokens_used: None,
            token_budget: None,
            time_used_seconds: None,
            checks: None,
            last_check: None,
        });
        file.fold.pending_handoff = Some(crate::PendingHandoff {
            context_handoff_id: crate::ContextHandoffId::new("h1"),
            from_provider_instance_id: ProviderInstanceId::new("codex"),
            from_model_selection: ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-6.1-terra".into(),
                options: None,
            },
            to_provider_instance_id: ProviderInstanceId::new("claude"),
            strategy: HandoffStrategy::FullThreadSummary,
            at: "2026-12-16T00:00:00Z".into(),
        });
        assert_eq!(
            LogEvent::Checkpoint(Box::new(Checkpoint {
                card: file.card.clone(),
                fold: file.fold.clone(),
            }))
            .line_version(),
            GOAL_LINE_VERSION
        );
        file.fold.branch_state = Some(BranchFoldState {
            active_head_run_id: Some(RunId::new("run_1")),
            pending_carryover: Some(PendingBranchCarryover {
                branch_seq: 10,
                target_head_run_id: RunId::new("run_1"),
            }),
            switch_count: 1,
        });
        assert_eq!(
            LogEvent::Checkpoint(Box::new(Checkpoint {
                card: file.card.clone(),
                fold: file.fold.clone(),
            }))
            .line_version(),
            BRANCH_LINE_VERSION
        );
        assert_eq!(
            CardFile::version_for_card(&file.card, &file.fold),
            CARD_FILE_BRANCH_VERSION
        );
        const {
            assert!(BRANCH_LINE_VERSION > GOAL_LINE_VERSION);
            assert!(BRANCH_LINE_VERSION > PROVIDER_SWITCHED_LINE_VERSION);
        }
    }
}
