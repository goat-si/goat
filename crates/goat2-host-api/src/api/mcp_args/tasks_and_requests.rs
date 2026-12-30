use goat2_contracts::ThreadId;
use serde::{Deserialize, Serialize};

use crate::api::{SurfaceResult, TaskCreateTarget};

pub use goat2_contracts::DecisionOption;

/// `task.create`: delegate a bounded task locally (via `thread.start`) or to a remote Pen 2 host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskCreateArgs {
    /// Optional per-spawn ceiling, intersected with the parent's ceiling.
    /// A key left out is false ([crate::api::mcp_call_args]).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::api::mcp_call_args::read_capability_ceiling"
    )]
    pub capabilities: Option<goat2_contracts::bot::BotSessionCapabilities>,
    pub task: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub target: Option<TaskCreateTarget>,
    #[serde(default)]
    pub runtime_mode: Option<goat2_contracts::RuntimeMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "goat2_contracts::serde_util::present_nonnull"
    )]
    pub interaction_mode: Option<goat2_contracts::ChildInteractionMode>,
    #[serde(default)]
    pub role: Option<goat2_contracts::ThreadStartMcpRole>,
    #[serde(default)]
    pub continue_from: Option<goat2_contracts::ProjectText>,
    #[serde(default)]
    pub isolation: Option<goat2_contracts::ThreadStartMcpIsolation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_strategy: Option<goat2_contracts::WorkspaceStrategy>,
    #[serde(default)]
    pub mode: Option<goat2_contracts::StartMode>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub client_request_id: Option<String>,
    #[serde(default)]
    pub machine: Option<goat2_contracts::MachineRef>,
    /// What this work is for (S1b): `coding` or `general`. Only a bot's thread may set it; the
    /// host records it as the new thread's `ThreadCard.botWorkKind`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "goat2_contracts::serde_util::present_nonnull"
    )]
    pub bot_work_kind: Option<goat2_contracts::BotWorkKindKnown>,
    /// Absolute paths of files on the caller's machine to attach (images or any file), at most 8
    /// (lane AT, docs/design/agent-attachments.md). Absent or empty attaches nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<String>>,
}

/// `task.read` / `goat_task_read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskReadArgs {
    pub task_id: ThreadId,
    #[serde(default)]
    pub host: Option<String>,
}

/// MCP `tasks/list`: lists delegated child and launched tasks owned by the calling thread.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskListArgs {
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
}

/// `task.cancel` / `goat_task_cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskCancelArgs {
    pub task_id: ThreadId,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
}

/// Status kind for `origin.report` (v1 `RemoteReportKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginReportStatus {
    Progress,
    Completed,
    Failed,
    NeedsInput,
}

impl OriginReportStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Progress => "progress",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::NeedsInput => "needs_input",
        }
    }
}

/// `origin.report`: send progress, completion, failure, or input request back to this thread's origin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OriginReportArgs {
    pub status: OriginReportStatus,
    pub summary: String,
    #[serde(default)]
    pub client_request_id: Option<String>,
    /// Absolute paths of files on this machine to deliver with the report (images or any file), at
    /// most 8 (lane AT, docs/design/agent-attachments.md). Absent or empty attaches nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<String>>,
}

/// `decision.request` / `goat_decision_request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DecisionRequestArgs {
    pub title: String,
    pub context: String,
    pub options: Vec<DecisionOption>,
    #[serde(default)]
    pub recommended: Option<String>,
    #[serde(default)]
    pub required_profile: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `user.send` / `goat_send_to_user`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UserSendArgs {
    pub kind: goat2_contracts::NotifyKind,
    pub text: String,
}

/// `request.ask` / `goat_ask`: a question, an approval, or a decision with options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestAskArgs {
    pub kind: AskKind,
    /// Shown in the inbox, at most 200 characters (longer text is cut).
    pub summary: String,
    #[serde(default)]
    pub detail: Option<String>,
    /// Required for `decision`: the choices a person picks from.
    #[serde(default)]
    pub options: Vec<DecisionOption>,
    /// `decision`: the option id the agent recommends. Silence never approves it.
    #[serde(default)]
    pub recommended: Option<String>,
    /// `question` with choices: 1 to 4 questions shown on one card in turn, each with 2 to 4
    /// options (v1 `OrchestrationV2UserInputQuestion`; limits of Claude's AskUserQuestion,
    /// which v1 maps to the same item).
    #[serde(default)]
    pub questions: Vec<goat2_contracts::UserInputQuestion>,
    /// RFC 3339 time when the request closes unanswered (v1 decision.request expiresAt). Expiry
    /// never approves: the asker is told it expired, which v1 reads as no.
    #[serde(default)]
    pub expires_at: Option<String>,
    /// When true (for `question` or `decision`, never `approval`), post the ask asynchronously
    /// and return `status: "ok"` immediately so the agent can continue working while waiting for
    /// the reply (injected mid-turn via steer when active, or as a wake when idle).
    #[serde(default)]
    pub non_blocking: Option<bool>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HtmlListArgs {
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskKind {
    Question,
    Approval,
    Decision,
}

/// `handoff.withdraw` / `goat_handoff_withdraw` (v1 `HandoffWithdrawInput`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HandoffWithdrawArgs {
    pub handoff_id: String,
}

/// Durable state of a request behind an operation's human handoff.
#[derive(Debug, Clone, PartialEq)]
pub enum HandoffObservation {
    Pending,
    Cancelled,
    Unknown,
    /// A domain may provide a separately persisted execution result.
    Result(Box<SurfaceResult>),
}
