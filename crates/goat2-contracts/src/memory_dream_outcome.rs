//! How a Dreaming (memory consolidation) run ended, published in the memory status so a client
//! that started a run in the background learns its result.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::MemoryDreamStatus;

/// How many settled runs [`crate::MemoryStatusSnapshot::dream_recent_outcomes`] keeps.
pub const MEMORY_DREAM_RECENT_OUTCOMES_MAX: usize = 8;

/// The end of one Dreaming run: completed, failed or skipped (with the reason).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryDreamRunOutcome {
    /// The run id `memory_dream_now` answered with.
    pub run_id: String,
    /// `completed`, `failed` or `skipped`.
    pub status: MemoryDreamStatus,
    pub finished_at: String,
    pub facts_written: u32,
    /// Why the run fell back to the local planner or failed in the model, as in the run report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fallback_reason: Option<String>,
    /// Why a run was skipped (`cancelled`, `memory_disabled`, `Queued on Home (leader: ...)`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub note: Option<String>,
    /// The host error that stopped a failed run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}
