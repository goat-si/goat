//! Wire types for 65% context fork pre-compaction and 9-section structured checkpoint summaries.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::ThreadId;

/// Context usage ratio (65%) at or above which pre-compaction context forking is recommended.
pub const PRE_COMPACTION_CONTEXT_RATIO_THRESHOLD: f64 = 0.65;

/// Deterministic 9-section structured checkpoint summary generated for context fork pre-compaction
/// and `HandoffStrategy::CheckpointSummary`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StructuredCheckpointSummary {
    /// Section 1: Primary Request and Intent.
    pub primary_request_and_intent: String,
    /// Section 2: Key Technical Concepts.
    pub key_technical_concepts: Vec<String>,
    /// Section 3: Files and Code Sections.
    pub files_and_code_sections: Vec<String>,
    /// Section 4: Errors and Fixes.
    pub errors_and_fixes: Vec<String>,
    /// Section 5: Problem Solving.
    pub problem_solving: Vec<String>,
    /// Section 6: All User Messages.
    pub all_user_messages: Vec<String>,
    /// Section 7: Pending Tasks.
    pub pending_tasks: Vec<String>,
    /// Section 8: Current Work.
    pub current_work: String,
    /// Section 9: Optional Next Step.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub optional_next_step: Option<String>,
}

/// Result of `pre_compact_fork` / `thread.pre_compact_fork`: newly forked thread seeded with a
/// 9-section structured checkpoint summary handoff.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PreCompactForkResult {
    pub thread_id: ThreadId,
    pub source_thread_id: ThreadId,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(type = "number")]
    #[schemars(with = "u64")]
    pub used_tokens: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(type = "number")]
    #[schemars(with = "u64")]
    pub max_tokens: u64,
    #[serde(with = "crate::serde_util::fraction")]
    #[ts(type = "number")]
    #[schemars(with = "f64", range(min = 0.0, max = 1.0))]
    pub usage_ratio: f64,
    #[serde(with = "crate::serde_util::fraction")]
    #[ts(type = "number")]
    #[schemars(with = "f64", range(min = 0.0, max = 1.0))]
    pub threshold_ratio: f64,
    pub checkpoint_summary: StructuredCheckpointSummary,
    pub rendered_markdown: String,
}
