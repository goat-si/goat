//! Diff scopes and checkpoint file summaries (Part 3, lane P3-D).
//!
//! Source: GOAT v1 @ 916b5ccc1b2: `apps/web/src/diffPanelStore.ts:25-29` (selection kinds),
//! `packages/contracts/src/orchestrationV2.ts:1213-1227` (`OrchestrationV2CheckpointFileSummary`,
//! `OrchestrationV2CheckpointFileTotals`). GOAT 2 adds the `thread` and `pr` scopes (PRD
//! `part3/diff.md`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

crate::open_enum! {
    /// The Changes tab scope: v1 selection kinds plus GOAT 2 `thread` (first turn to now) and `pr`.
    pub enum DiffScope => DiffScopeKnown {
    /// This turn (v1 `turn`).
    Turn => "turn",
    /// GOAT 2: from the first turn's start checkpoint to the working tree, one git diff.
    Thread => "thread",
    Uncommitted => "uncommitted",
    Staged => "staged",
    Unstaged => "unstaged",
    /// Branch vs base (v1 `branch`).
    Branch => "branch",
    ToolCall => "tool-call",
    /// GOAT 2: the linked pull request's diff.
    Pr => "pr",
    }
}

/// v1 `OrchestrationV2CheckpointFileSummary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointFileSummary {
    pub path: String,
    pub kind: String,
    pub additions: u32,
    pub deletions: u32,
}

/// v1 `OrchestrationV2CheckpointFileTotals`: sent only when `files` is a prefix of the full list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointFileTotals {
    pub count: u32,
    pub additions: u32,
    pub deletions: u32,
}
