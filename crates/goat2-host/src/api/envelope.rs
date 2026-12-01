//! The v1 agent-surface result envelope (`packages/contracts/src/agentSurface/envelope.ts`),
//! reduced to the three shapes: `ok` + value, `error` + code/reason/retryable, `needs_human`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// v1 `AgentSurfaceErrorCode` (from goat2-contracts).
pub use goat2_contracts::AgentSurfaceErrorCode as ErrorCode;

/// v1 `AgentSurfaceError`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceError {
    pub code: ErrorCode,
    /// The domain's own reason, such as `child_budget` or `no_active_run`.
    pub reason: String,
    pub message: String,
    /// True only when repeating the call cannot duplicate an effect.
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl SurfaceError {
    pub fn new(
        code: ErrorCode,
        reason: impl Into<String>,
        message: impl Into<String>,
        retryable: bool,
    ) -> Self {
        Self {
            code,
            reason: reason.into(),
            message: message.into(),
            retryable,
            details: None,
        }
    }
}

/// v1 `AgentSurfaceHandoff`: what a person has to finish.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Handoff {
    pub handoff_id: String,
    pub kind: String,
    pub title: String,
    pub state: String,
    pub expires_at: Option<String>,
    pub target_path: String,
}

/// v1 `AgentSurfaceNextCall`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NextCall {
    pub after: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
}

/// The blocked tool call where a `goat_run` code cell paused for human approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellAbortBlockedCall {
    pub step_index: u32,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args_summary: Option<String>,
}

/// Compact summary attached to `SurfaceResult::NeedsHuman` when a `goat_run` cell aborts on
/// approval so the caller can resume deterministically via `lineageId` within ACP's 8 KiB budget.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellAbortSummary {
    pub journal_id: String,
    pub lineage_id: String,
    pub completed_count: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_keys: Vec<String>,
    pub blocked_call: CellAbortBlockedCall,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub possibly_landed_call_ids: Vec<u64>,
}

/// v1 `AgentSurfaceResult`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SurfaceResult {
    Ok {
        value: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        meta: Option<Value>,
        /// Screenshots for the live tool result (screen_run). Never serialized, so they never
        /// reach a log, a stored line or a JSON reply; only the MCP edge turns them into image
        /// content.
        #[serde(skip)]
        images: Vec<crate::screen::app_port::AppImage>,
    },
    Error {
        error: SurfaceError,
    },
    /// Not a failure: retrying would start a second human flow.
    NeedsHuman {
        handoff: Handoff,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<NextCall>,
        #[serde(rename = "cellAbort", default, skip_serializing_if = "Option::is_none")]
        cell_abort: Option<Box<CellAbortSummary>>,
    },
}

impl SurfaceResult {
    pub fn ok(value: impl Serialize) -> Self {
        Self::Ok {
            value: serde_json::to_value(value).unwrap_or(Value::Null),
            meta: None,
            images: Vec::new(),
        }
    }

    pub fn err(
        code: ErrorCode,
        reason: impl Into<String>,
        message: impl Into<String>,
        retryable: bool,
    ) -> Self {
        Self::Error {
            error: SurfaceError::new(code, reason, message, retryable),
        }
    }

    pub fn is_ok(&self) -> bool {
        matches!(self, Self::Ok { .. })
    }
}

impl From<SurfaceError> for SurfaceResult {
    fn from(error: SurfaceError) -> Self {
        Self::Error { error }
    }
}
