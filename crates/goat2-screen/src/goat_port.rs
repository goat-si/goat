//! Host bridge port for Universal Code Mode (`goat_run`, D-2026-12-01-R §9.5).

use std::sync::Arc;
use std::sync::atomic::AtomicU32;

use goat2_contracts::CodeCellCompletedStep;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::journal::CellJournalStore;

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

/// Execution mode for a QuickJS cell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CellMode {
    /// Existing Computer Use / browser tab cell (`goat_screen_run`).
    #[default]
    Screen,
    /// Universal Code Mode cell (`goat_run` / `code.run`).
    Code,
}

impl CellMode {
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Screen => "screen",
            Self::Code => "code",
        }
    }
}

/// Outcome of a single `goat.call` / `goat.describe` / `goat.task` invocation through `GoatCallPort`.
#[derive(Debug, Clone, PartialEq)]
pub enum GoatCallOutcome {
    Ok {
        value: Value,
    },
    Error {
        code: String,
        reason: String,
        message: String,
        retryable: bool,
        effect_started: bool,
    },
    NeedsHuman {
        handoff: Handoff,
        next: Option<NextCall>,
    },
}

/// Per-call metadata passed into `GoatCallPort::call` for EVERY inner call (reads AND writes)
/// so the host can bind a `tokio::task_local!` `ActiveCodeCellCall` strictly to that call's task.
#[derive(Debug, Clone, Default)]
pub struct CodeCellCallMeta {
    pub step_index: Option<u32>,
    pub fingerprint: Option<String>,
    pub call_line: Option<u32>,
}

/// Host port invoked by `ScreenChild::run_with_engine` when a Code Mode cell calls `goat.*`.
#[async_trait::async_trait]
pub trait GoatCallPort: Send + Sync {
    /// Resolve any tool alias (e.g. `goat_thread_wait`, `goat_task_create`, `goat_thread_read`)
    /// to its canonical registry path (e.g. `thread.wait`, `task.create`, `thread.read`), or
    /// `None` if unknown.
    fn canonical_path(&self, _raw: &str) -> Option<String> {
        None
    }

    /// Returns `Some(true)` if `path` is strictly read-only (admitted to the parallel read lane),
    /// `Some(false)` if it mutates/is destructive (serialized on the single write lane), or `None`
    /// if unknown (treated conservatively as non-read-only).
    fn is_read_only(&self, path: &str) -> Option<bool>;

    /// Execute a GOAT tool call (or `goat.describe` when `path == "goat.describe"` / `"surface.describe"`).
    async fn call(
        &self,
        path: &str,
        args: Value,
        idempotency_key: Option<String>,
        meta: CodeCellCallMeta,
    ) -> GoatCallOutcome;

    /// Redact secrets from free-form text before building `CellAbortSummary` or approval metadata.
    fn redact_text(&self, text: &str) -> String;
}

/// Per-cell context required when running a cell in `CellMode::Code`.
#[derive(Clone)]
pub struct CodeCellRunContext {
    pub lineage_id: String,
    pub port: Arc<dyn GoatCallPort>,
    pub journal: Arc<CellJournalStore>,
    /// Shared across all cells in the same turn to enforce `CODE_TASKS_PER_TURN_MAX` (8).
    pub turn_task_count: Arc<AtomicU32>,
}

/// Structured abort payload returned when a Code Mode cell pauses on a human approval gate.
#[derive(Debug, Clone, PartialEq)]
pub struct CellNeedsHumanAbort {
    pub handoff: Handoff,
    pub next: Option<NextCall>,
    pub blocked_step: u32,
    pub blocked_path: String,
    pub blocked_line: Option<u32>,
    pub blocked_args: Value,
    pub cell_abort: CellAbortSummary,
    pub completed_steps: Vec<CodeCellCompletedStep>,
}
