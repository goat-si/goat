//! Host bridge port for Universal Code Mode (`goat_run`, D-2026-12-01-R §9.5).

use std::sync::Arc;
use std::sync::atomic::AtomicU32;

use goat2_contracts::{
    CODE_CALLS_PER_CELL_MAX, CODE_CONSOLE_BYTES, CODE_PENDING_CALLS_MAX, CODE_RETURN_BYTES,
    CodeCellCompletedStep,
};
use serde_json::Value;

use crate::api::{CellAbortSummary, Handoff, NextCall};
use crate::screen::journal::CellJournalStore;

/// Effective runtime ceilings for Universal Code Mode (`goat_run`) cells, distinct from
/// the tighter screen-cell `AppLimits` defaults used by `goat_screen_run`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeCellLimits {
    pub calls_per_cell: u32,
    pub pending_calls: u32,
    pub return_bytes: u32,
    pub console_bytes: u32,
}

impl Default for CodeCellLimits {
    fn default() -> Self {
        Self {
            calls_per_cell: CODE_CALLS_PER_CELL_MAX,
            pending_calls: CODE_PENDING_CALLS_MAX,
            return_bytes: CODE_RETURN_BYTES,
            console_bytes: CODE_CONSOLE_BYTES,
        }
    }
}

impl CodeCellLimits {
    /// Parse lowering-only Code Mode limits from a cell `limits` JSON object, clamping each
    /// field into `1..=default` and ignoring absent, zero, or out-of-range values.
    pub fn from_limits_json(limits: &Value) -> Self {
        let defaults = Self::default();
        let read = |key: &str, default: u32| {
            limits
                .get(key)
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .filter(|&v| v >= 1)
                .map_or(default, |v| v.min(default))
        };
        Self {
            calls_per_cell: read("callsPerCell", defaults.calls_per_cell),
            pending_calls: read("pendingCalls", defaults.pending_calls),
            return_bytes: read("returnBytes", defaults.return_bytes),
            console_bytes: read("consoleBytes", defaults.console_bytes),
        }
    }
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
    pub parallel: bool,
}

/// Host port invoked by `ScreenChild::run_with_engine` when a Code Mode cell calls `goat.*`.
#[async_trait::async_trait]
pub trait GoatCallPort: Send + Sync {
    /// Resolve any tool alias (e.g. `goat_thread_wait`, `goat_task_create`, `goat_thread_read`)
    /// to its canonical registry path (e.g. `thread.wait`, `task.create`, `thread.read`), with the
    /// arguments as that path takes them. What is unknown stays as it is.
    fn canonical_call(&self, raw: &str, args: Value) -> (String, Value) {
        (raw.to_owned(), args)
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

    /// Returns `true` when the calling thread is in read-only Plan mode, so `screen/child.rs`
    /// refuses browser tab, cursor, and desktop app calls from inside `code.run` (`goat_run`).
    async fn is_plan_mode(&self) -> bool {
        false
    }

    /// Emit a redacted, bounded mid-cell progress notification immediately without waiting for
    /// cell completion (`goat.notify(message)`).
    async fn notify(&self, _seq: u32, _message: String) {}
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
