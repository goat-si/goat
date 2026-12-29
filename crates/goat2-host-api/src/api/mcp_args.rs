//! The MCP-side arguments and grants of the host API (split from api.rs, PART_HOT Wave 0b).

use super::*;

// ---------------------------------------------------------------- MCP

/// What an authenticated MCP bearer token stands for (per-thread token or external client token).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpGrant {
    pub thread_id: ThreadId,
    pub process_generation: u64,
    pub host_generation: u64,
    /// Model selected when this grant was issued, if known.
    pub model_id: Option<String>,
    /// Bound when this process starts; only drivers with trustworthy approval identity may run cells.
    pub screen_capable: bool,
    /// Provider driver slug when known (e.g. `"antigravity"`, `"acpRegistry"`, `"codex"`),
    /// used to apply tighter outbound MCP payload caps for ACP/Antigravity callers and Code Mode
    /// capability probing.
    pub driver_kind: Option<String>,
    /// Provider instance identifier bound to this thread when the token was issued.
    pub provider_instance_id: Option<String>,
    /// Per-provider Code Mode setting (`auto` or `off`, default `auto`).
    pub code_mode_setting: goat2_contracts::ProviderCodeMode,
    /// What MCP `tools/list` shows this caller: [HostSettings::agent_tool_listing](goat2_contracts::HostSettings::agent_tool_listing)
    /// when the token was issued for an agent GOAT runs (fixed for that agent process, like Code
    /// Mode); `Core` for outside clients. Every tool stays callable by name either way.
    pub agent_tool_listing: goat2_contracts::AgentToolListing,
    /// External MCP client token grant when authenticated outside a GOAT thread (`None` for thread tokens).
    pub client: Option<crate::auth::ClientTokenGrant>,
    /// Set when an outside client acts as this thread for one Aside turn: what has to hold at each use of the grant.
    pub aside_turn: Option<AsideTurnRef>,
}

/// The Aside turn a thread's grant was handed out for, and the client token that asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsideTurnRef {
    pub lease_id: u64,
    pub run_id: RunId,
    pub client_token_id: String,
}

/// What a call that named an Aside turn may act as.
#[derive(Debug)]
pub enum AsideTurnMatch {
    /// The turn's thread.
    Thread(Box<McpGrant>),
    /// The turn runs, but this client may not act as its thread. It stays an outside client.
    NotAllowed,
    /// No turn with this id runs now.
    NotRunning,
}

/// The cells `tools/list` shows Aside. The rest of its list is the one of every outside client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsideToolList {
    pub code_mode: bool,
}

impl McpGrant {
    /// Build an MCP grant for an authenticated external client token outside any GOAT thread.
    pub fn outside_client(client: crate::auth::ClientTokenGrant) -> Self {
        Self {
            thread_id: ThreadId::from(format!("client:{}", client.token_id)),
            process_generation: 0,
            host_generation: 0,
            model_id: None,
            screen_capable: false,
            driver_kind: None,
            provider_instance_id: None,
            code_mode_setting: goat2_contracts::ProviderCodeMode::Off,
            agent_tool_listing: goat2_contracts::AgentToolListing::Core,
            client: Some(client),
            aside_turn: None,
        }
    }
}

/// Ephemeral per-call context of an in-flight call (read or write) inside a `goat_run` code cell
/// propagated strictly via `tokio::task_local!` (`ACTIVE_CODE_CELL_CALL`) so approval gates
/// (`control::gate`, `grants`) can embed `CodeCellApprovalMeta` directly into `RequestOpened` and
/// restrict approval scope to 1-call-only `(lineage_id, step_index, fingerprint)`.
#[derive(Clone)]
pub struct ActiveCodeCellCall {
    pub cell_id: String,
    pub lineage_id: String,
    pub step_index: u32,
    pub path: String,
    pub fingerprint: String,
    pub call_line: Option<u32>,
    pub args_summary: Option<String>,
    pub completed_steps: Vec<goat2_contracts::CodeCellCompletedStep>,
    pub redacted_script: Arc<String>,
}

/// The caller of an MCP tool: the run active in the token's thread at call time.
/// Server-issued; never taken from tool arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub thread_id: ThreadId,
    pub run_id: RunId,
    pub process_generation: u64,
    pub kind: ThreadKind,
}

/// `thread.start` / `goat_thread_start` input: lane C's [goat2_contracts::ThreadStartMcpInput]
/// (C5-41, v1 task.create). [thread_start_input] and [thread_start_target] build one with every
/// optional field absent, for struct-update syntax.
pub use goat2_contracts::{ThreadStartMcpInput, ThreadStartMcpOptions, ThreadStartMcpTarget};

/// A `thread.start` input with only the task set.
pub fn thread_start_input(task: impl Into<String>) -> ThreadStartMcpInput {
    ThreadStartMcpInput {
        capabilities: None,
        interaction_mode: None,
        task: task.into(),
        title: None,
        cwd: None,
        model: None,
        target: None,
        runtime_mode: None,
        role: None,
        continue_from: None,
        isolation: None,
        mode: None,
        timeout_ms: None,
        client_request_id: None,
        machine: None,
        bot_work_kind: None,
        attachments: None,
    }
}

/// A `thread.start` target with every field absent.
pub fn thread_start_target() -> ThreadStartMcpTarget {
    ThreadStartMcpTarget {
        provider_instance_id: None,
        driver: None,
        model: None,
        options: None,
    }
}

/// `thread.set_model`: change an existing thread's model and/or reasoning options (e.g.
/// `thought_level`, `reasoningEffort`, `effort`) while keeping its conversation and worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadSetModelArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub model_selection: super::mcp_model_target::ThreadModelSelectionPatch,
    pub client_request_id: String,
}

/// `thread.send`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadSendArgs {
    pub thread_id: ThreadId,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default, alias = "message")]
    pub text: String,
    /// Only the modes this build knows: an unknown one is `invalid_params` at decode, before the
    /// host sees the call (P0 2026-12-03: `mode: "queue"` reached the store and fenced the thread).
    #[serde(default, deserialize_with = "known_send_mode")]
    pub mode: Option<goat2_contracts::InputMode>,
    #[serde(default)]
    pub client_request_id: Option<String>,
    /// Wait for the reply after sending: the result adds `reply` (a [goat2_contracts::ThreadReplyWait]
    /// for this input) or `replyUnavailable`. The send is never undone by the wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_for_reply: Option<bool>,
    /// With `waitForReply`: how long to wait, at most 60 000 ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_timeout_ms: Option<u64>,
    /// Outside-client-only external mailbox peer id (`ext:<tokenId>:<id>`) registered via
    /// `mailbox.register` so the target GOAT thread can reply back asynchronously.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    /// Absolute paths of files on the caller's machine to attach (images or any file), at most 8
    /// (lane AT, docs/design/agent-attachments.md). Absent or empty attaches nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<String>>,
}

/// `artifact.pull`: copy one file of a thread on a linked machine into this thread's `artifacts/`
/// folder (lane AT, docs/design/agent-attachments.md section 2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactPullArgs {
    /// The machine: a linked peer's name, nodeId or bound deviceId.
    pub host: String,
    /// The thread on that machine whose boundary holds the file.
    pub thread_id: ThreadId,
    /// Absolute path of the file on that machine.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
}

/// `artifact.push`: copy one file of this thread's boundary into a thread's `artifacts/` folder on
/// a linked machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactPushArgs {
    /// The machine: a linked peer's name, nodeId or bound deviceId.
    pub host: String,
    /// The thread on that machine that receives the file.
    pub thread_id: ThreadId,
    /// Absolute path of the file on this machine.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
}

/// `thread.send` `mode`: one of the known [goat2_contracts::InputMode] values. The error names no
/// value, so the reply never quotes what the caller sent.
fn known_send_mode<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<goat2_contracts::InputMode>, D::Error> {
    Ok(Option::<goat2_contracts::InputModeKnown>::deserialize(d)?.map(Into::into))
}

/// `thread.turn_diff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadTurnDiffArgs {
    pub thread_id: ThreadId,
    pub from_turn_count: u32,
    pub to_turn_count: u32,
    #[serde(default)]
    pub ignore_whitespace: Option<bool>,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// `thread.read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadReadArgs {
    pub thread_id: ThreadId,
    #[serde(default)]
    pub host: Option<String>,
    /// Read items with seq below this; omit for the latest.
    #[serde(default, alias = "beforePosition")]
    pub before: Option<u64>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_position: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_chars_per_item: Option<u32>,
}

/// `thread.status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadStatusArgs {
    pub thread_id: ThreadId,
    #[serde(default)]
    pub host: Option<String>,
}

/// How remote/launched reports are delivered back to the origin thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReportDeliveryMode {
    #[default]
    Wake,
    Inbox,
    None,
}

/// `thread.launch`: launch a top-level thread locally or on a remote Pen 2 peer host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadLaunchArgs {
    /// Optional per-spawn ceiling, intersected with the launcher's ceiling.
    /// A key left out is false ([super::mcp_call_args]).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::mcp_call_args::read_capability_ceiling"
    )]
    pub capabilities: Option<goat2_contracts::bot::BotSessionCapabilities>,
    pub title: String,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub project_id: Option<goat2_contracts::ProjectId>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub scratch: Option<bool>,
    #[serde(default)]
    pub generate_title: Option<bool>,
    /// providerInstanceId is read as an alias of instanceId.
    #[serde(
        default,
        deserialize_with = "super::mcp_model_target::read_launch_model_selection"
    )]
    pub model_selection: Option<super::mcp_model_target::LaunchModelSelection>,
    #[serde(default)]
    pub runtime_mode: Option<goat2_contracts::RuntimeMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "goat2_contracts::serde_util::present_nonnull"
    )]
    pub interaction_mode: Option<goat2_contracts::LaunchInteractionMode>,
    #[serde(default)]
    pub workspace_strategy: Option<goat2_contracts::WorkspaceStrategy>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub notify_on_completion: Option<bool>,
    /// False makes an independent thread: no parent, no `launchedBy`, no completion wake (#7242).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked: Option<bool>,
    #[serde(default)]
    pub report_delivery: Option<ReportDeliveryMode>,
    #[serde(default)]
    pub client_request_id: Option<String>,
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
    /// Outside clients only: show the thread under this thread of this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_thread_id: Option<ThreadId>,
    /// Outside clients only: the external job the thread joins, one this client made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<goat2_contracts::ExternalJobId>,
    /// Outside clients only: the client's own key for the job; the first launch with it makes the job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_key: Option<String>,
    /// Outside clients only: the client's session, whose launches share a job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_key: Option<String>,
    /// Outside clients only: the title of a job this launch makes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_title: Option<String>,
    /// Outside clients only: the client's name for its agent. Display only; no check reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

/// `task.create`: delegate a bounded task locally (via `thread.start`) or to a remote Pen 2 host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskCreateArgs {
    /// Optional per-spawn ceiling, intersected with the parent's ceiling.
    /// A key left out is false ([super::mcp_call_args]).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::mcp_call_args::read_capability_ceiling"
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

/// Detail level for MCP list/search responses (`"summary"` compact default, `"full"` full records).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListDetail {
    #[default]
    Summary,
    Full,
}

impl ListDetail {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Summary => "summary",
            Self::Full => "full",
        }
    }
}

/// `thread.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadListArgs {
    #[serde(default)]
    pub include_finished: Option<bool>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub project_id: Option<goat2_contracts::ProjectId>,
    #[serde(default)]
    pub all_projects: Option<bool>,
    #[serde(default)]
    pub all_hosts: Option<bool>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub statuses: Option<Vec<String>>,
    #[serde(default)]
    pub title_contains: Option<String>,
    #[serde(default)]
    pub settled: Option<bool>,
    #[serde(default)]
    pub snoozed: Option<bool>,
    #[serde(default)]
    pub include_subagents: Option<bool>,
    #[serde(default)]
    pub detail: Option<ListDetail>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
}

/// `thread.wait`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadWaitArgs {
    pub thread_id: ThreadId,
    /// At most 60 000.
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_delegated_work_settled: Option<bool>,
    /// Reply mode (with `inputId` or `returnReply`): resolve on the first run end, or open
    /// request, after this log sequence (`thread.send`'s `baselineSeq`, or an earlier
    /// `nextAfterSeq`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_seq: Option<u64>,
    /// Reply mode: only the run that carries this input counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_id: Option<goat2_contracts::InputId>,
    /// Reply mode: include the run's final assistant message as `replyText`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_reply: Option<bool>,
}

/// `thread.replies_inbox` (lane goat2_mcp_reply_delivery S3): an outside MCP client's replies after its cursor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadRepliesInboxArgs {
    /// Return deliveries after this one (the last `nextAfterDeliveryId`); absent from the start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_delivery_id: Option<String>,
    /// At most this many (1 to 100, default 50).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

impl ThreadWaitArgs {
    /// Whether the caller asked for the reply shape ([goat2_contracts::ThreadReplyWait]).
    pub fn reply_mode(&self) -> bool {
        self.after_seq.is_some() || self.input_id.is_some() || self.return_reply.is_some()
    }
}

/// [crate::core::Host::interrupt_thread]: interrupt one run of a thread (stop_agents; P5-M's
/// v1 `thread.interrupt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InterruptArgs {
    pub thread_id: ThreadId,
    /// Only this run; another active run, or none, answers already_finished and does nothing.
    /// Absent: the active run, or nothing_to_interrupt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    /// Recorded on the run's run.finished when it ends interrupted; nothing when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Who stopped it, recorded as run.finished stoppedBy when the run ends interrupted
    /// (stop_agents: the person; P5-M's agent-initiated thread.interrupt: none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<goat2_contracts::StoppedBy>,
    /// The full Stop (hold plus stopping wait-mode children): not built yet, refused.
    #[serde(default)]
    pub stop_cascade: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
}

impl InterruptArgs {
    /// Builds a non-cascading person-initiated stop request for `thread_id`.
    pub fn person_stop(thread_id: ThreadId, reason: String) -> Self {
        Self {
            thread_id,
            run_id: None,
            reason: Some(reason),
            stopped_by: Some(goat2_contracts::StoppedBy::Person),
            stop_cascade: false,
            client_request_id: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterruptStatus {
    Interrupted,
    AlreadyFinished,
    NothingToInterrupt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterruptOutcome {
    pub status: InterruptStatus,
    /// interrupted: the run interrupted. already_finished: the thread's active run now (a
    /// replacement), if any; it was left alone. nothing_to_interrupt: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    pub stop_cascade: bool,
    /// Wait-mode children stopped with it: none (an interrupt never cascades; their waits end
    /// with the run and they keep running).
    pub children_stopped: Vec<ThreadId>,
}

/// MCP interrupt input, restricted to the caller's child. Locally `run_id` is optional
/// (defaults to the active run, saving a pre-call read); pass `run_id` to bind retries strictly
/// to one run past 24h key expiry or when targeting a remote host.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadInterruptArgs {
    pub thread_id: ThreadId,
    /// The machine that owns the thread (a peer's node id or name), for a thread launched there;
    /// omit (or name this machine) for a local thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    pub reason: Option<String>,
    #[serde(default)]
    pub stop_cascade: bool,
    pub client_request_id: String,
}

/// The refusal of `runId` with `stopCascade: true`, which stops the whole thread (GOAT 1
/// `OrchestratorMcpService.ts:3616-3620` @ 916b5ccc1b2).
pub const STOP_CASCADE_WITH_RUN_ID: &str = "stopCascade stops the whole thread; omit runId.";

/// `thread.stop`: stop the thread's current run without sending it anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadStopArgs {
    pub thread_id: ThreadId,
    /// The machine that owns the thread (a peer's node id or name), for a thread launched there;
    /// omit (or name this machine) for a local thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// What `thread.resend` answers a thread's "The engine could not start. Retry or drop?" with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResendChoice {
    /// Send the held messages again (nothing reached the engine).
    Resend,
    /// Discard the held messages.
    Drop,
}

impl ResendChoice {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Resend => "resend",
            Self::Drop => "drop",
        }
    }
}

/// `thread.resend`: answer a thread's pending engine-start Retry or drop, on this machine or,
/// with `host`, on the machine that owns the thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadResendArgs {
    pub thread_id: ThreadId,
    /// The machine that owns the thread (a peer's node id or name); omit (or name this machine)
    /// for a local thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub choice: ResendChoice,
    pub client_request_id: String,
}

/// `thread.report_result` (worker threads; becomes the parent's `child.reported`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReportResultArgs {
    pub outcome: ReportOutcome,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commits: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_requests: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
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

/// `thread.search` / `goat_thread_search`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadSearchArgs {
    pub query: String,
    #[serde(default)]
    pub project_id: Option<goat2_contracts::ProjectId>,
    #[serde(default)]
    pub all_projects: Option<bool>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub detail: Option<ListDetail>,
    #[serde(default)]
    pub host: Option<String>,
    /// `thread`, `subtree`, `project` or `all` (W4-1); absent keeps `projectId` / `allProjects`.
    #[serde(default)]
    pub scope: Option<goat2_contracts::ThreadSearchScope>,
    /// The thread a `thread` or `subtree` scope starts at; the caller's own thread when absent.
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    /// Only messages written at or after this time (RFC 3339 or `YYYY-MM-DD` UTC).
    #[serde(default)]
    pub since: Option<String>,
    /// Only messages written before this time (a bare date covers that whole day).
    #[serde(default)]
    pub until: Option<String>,
    /// `user` or `assistant` (tool output is not indexed).
    #[serde(default)]
    pub role: Option<String>,
    /// Hits kept per thread (1..=20); 5 for a `thread` / `subtree` scope, else 1.
    #[serde(default)]
    pub hits_per_thread: Option<u32>,
    /// Neighbouring messages per hit on each side (0..=3); 1 for a `thread` / `subtree` scope.
    #[serde(default)]
    pub context: Option<u32>,
}

/// `thread.unwatch` / `goat_thread_unwatch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadUnwatchArgs {
    pub thread_id: ThreadId,
    #[serde(default)]
    pub host: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportOutcome {
    Succeeded,
    Failed,
    Blocked,
    Cancelled,
}

/// `user.send` / `goat_send_to_user`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UserSendArgs {
    pub kind: goat2_contracts::NotifyKind,
    pub text: String,
}

/// `queued_run.start` (v1 lifecycle.ts @916b5ccc1b2; P5-M owns its catalog entry): start one
/// queued input of a stopped child thread now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueuedRunStartArgs {
    pub thread_id: ThreadId,
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// The queued input's id, as queue.list names it.
    pub queued_run_id: goat2_contracts::InputId,
    /// The MCP key: a retry with the same key and arguments replays the first outcome.
    #[serde(default)]
    pub client_request_id: Option<String>,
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

pub use goat2_contracts::DecisionOption;

/// \`bot.notes_read\` / \`goat_bot_notes_read\`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotNotesReadArgs {
    /// Words to match older notes against (the newest notes always show).
    #[serde(default)]
    pub query: Option<String>,
}

/// A condition watched by `bot.wait_until`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WaitCondition {
    UrlContains { url: String, text: String },
    UrlMissing { url: String, text: String },
    FileExists { path: String },
    FileMissing { path: String },
    FileChanged { path: String },
    ProcessGone { pid: u32 },
    ThreadIdle { thread_id: ThreadId },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotWaitUntilArgs {
    pub condition: WaitCondition,
    #[serde(default)]
    pub ttl_seconds: Option<u64>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotListWaitsArgs {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotCancelWaitArgs {
    pub wait_id: String,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[cfg(test)]
mod wait_args_tests {
    use super::*;

    #[test]
    fn wait_arguments_use_tagged_conditions_and_reject_unknown_fields() {
        let args: BotWaitUntilArgs = serde_json::from_str(
            r#"{"condition":{"kind":"thread_idle","threadId":"thread-1"},"ttlSeconds":60}"#,
        )
        .unwrap();
        assert_eq!(args.ttl_seconds, Some(60));
        assert!(matches!(args.condition, WaitCondition::ThreadIdle { .. }));
        assert!(serde_json::from_str::<BotListWaitsArgs>(r#"{"extra":true}"#).is_err());
        assert!(
            serde_json::from_str::<BotCancelWaitArgs>(r#"{"waitId":"x","extra":true}"#).is_err()
        );
    }
}

/// `bot.propose` / `goat_bot_propose`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotProposeArgs {
    pub name: String,
    #[serde(default)]
    pub face: Option<goat2_contracts::BotFace>,
    pub purpose: String,
    #[serde(default)]
    pub instructions: Option<String>,
    pub reason: String,
    pub client_request_id: String,
}

/// `bot.proposals`: reconcile the calling bot's proposal request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotProposalsArgs {
    pub client_request_id: String,
}

/// \`bot.notes_change\` / \`goat_bot_notes_change\`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotNotesChangeArgs {
    /// The note, one line, at most 500 characters (longer is cut).
    pub note: String,
    /// The text of the earlier note this one replaces.
    #[serde(default)]
    pub replaces: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProactiveMuteKind {
    Repo,
    Project,
    Slack,
    Discord,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProactiveMuteTarget {
    pub source: ProactiveMuteKind,
    pub id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProactiveChannelSource {
    Slack,
    Discord,
}

/// A channel to watch, or to stop watching.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProactiveChannelTarget {
    pub source: ProactiveChannelSource,
    pub id: String,
    /// Left out, the host finds the connection that sees the channel.
    #[serde(default)]
    pub connection_id: Option<String>,
}

/// Something to look out for: words in the watched channels, or news at a web address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProactiveWatchAdd {
    #[serde(default)]
    pub words: Option<Vec<String>>,
    /// The https address of a page or feed, as the person wrote it.
    #[serde(default)]
    pub url: Option<String>,
    /// Only these watched channels (`slack:<id>`, `discord:<id>`).
    #[serde(default)]
    pub channels: Option<Vec<String>>,
    #[serde(default)]
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProactiveWatchChange {
    pub id: String,
    #[serde(default)]
    pub muted: Option<bool>,
    /// `null` removes the end.
    #[serde(default, deserialize_with = "present_or_null")]
    pub expires_at: Option<Option<String>>,
}

fn present_or_null<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

/// `bot.proactive_update` / `goat_bot_proactive_update`. A field left out stays as it is. Watching a
/// channel only reads it: no field lets the bot post.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotProactiveUpdateArgs {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub level: Option<goat2_contracts::ProactiveLevel>,
    /// True pauses until resumed, false resumes.
    #[serde(default)]
    pub paused: Option<bool>,
    #[serde(default)]
    pub pause_hours: Option<u32>,
    /// A local time (`2026-12-23T09:00`) or one with an offset.
    #[serde(default)]
    pub pause_until: Option<String>,
    #[serde(default)]
    pub morning_briefing: Option<bool>,
    /// `HH:MM`, 24-hour.
    #[serde(default)]
    pub morning_time: Option<String>,
    /// 0 is Sunday, 6 is Saturday.
    #[serde(default)]
    pub morning_weekdays: Option<Vec<u8>>,
    #[serde(default)]
    pub nudges: Option<bool>,
    #[serde(default)]
    pub threads: Option<bool>,
    #[serde(default)]
    pub github: Option<bool>,
    #[serde(default)]
    pub mute: Option<ProactiveMuteTarget>,
    #[serde(default)]
    pub unmute: Option<ProactiveMuteTarget>,
    #[serde(default)]
    pub add_channels: Option<Vec<ProactiveChannelTarget>>,
    #[serde(default)]
    pub remove_channels: Option<Vec<ProactiveChannelTarget>>,
    /// Whether the listed Slack channels are read.
    #[serde(default)]
    pub slack: Option<bool>,
    /// Whether the listed Discord channels are read.
    #[serde(default)]
    pub discord: Option<bool>,
    /// The bot chose this itself; the person did not ask for these channels.
    #[serde(default)]
    pub own_choice: Option<bool>,
    #[serde(default)]
    pub add_watches: Option<Vec<ProactiveWatchAdd>>,
    #[serde(default)]
    pub update_watches: Option<Vec<ProactiveWatchChange>>,
    /// Ids of the rules to remove.
    #[serde(default)]
    pub remove_watches: Option<Vec<String>>,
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

/// Project create input with the required MCP retry key.
/// `project.list` MCP arguments: `goat2_contracts::ProjectListInput` plus optional `detail`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectListArgs {
    #[serde(flatten)]
    pub input: goat2_contracts::ProjectListInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<ListDetail>,
}

impl From<goat2_contracts::ProjectListInput> for ProjectListArgs {
    fn from(input: goat2_contracts::ProjectListInput) -> Self {
        Self {
            input,
            detail: None,
        }
    }
}

impl<'de> serde::Deserialize<'de> for ProjectListArgs {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut value = serde_json::Value::deserialize(deserializer)?;
        let fields = value
            .as_object_mut()
            .ok_or_else(|| D::Error::custom("expected an object"))?;
        let detail = match fields.remove("detail") {
            Some(serde_json::Value::Null) => {
                return Err(D::Error::custom("detail must be \"summary\" or \"full\""));
            }
            Some(raw) => Some(serde_json::from_value(raw).map_err(D::Error::custom)?),
            None => None,
        };
        let input = serde_json::from_value(value).map_err(D::Error::custom)?;
        Ok(Self { input, detail })
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCreateArgs {
    #[serde(flatten)]
    pub input: goat2_contracts::ProjectCreateInput,
    pub client_request_id: String,
}

impl<'de> serde::Deserialize<'de> for ProjectCreateArgs {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut value = serde_json::Value::deserialize(deserializer)?;
        let fields = value
            .as_object_mut()
            .ok_or_else(|| D::Error::custom("expected an object"))?;
        let key = fields
            .remove("clientRequestId")
            .ok_or_else(|| D::Error::missing_field("clientRequestId"))?;
        let client_request_id = serde_json::from_value(key).map_err(D::Error::custom)?;
        let input = serde_json::from_value(value).map_err(D::Error::custom)?;
        Ok(Self {
            input,
            client_request_id,
        })
    }
}

/// Project update input with the required MCP retry key.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUpdateArgs {
    #[serde(flatten)]
    pub input: goat2_contracts::ProjectUpdateInput,
    pub client_request_id: String,
}

impl<'de> serde::Deserialize<'de> for ProjectUpdateArgs {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut value = serde_json::Value::deserialize(deserializer)?;
        let fields = value
            .as_object_mut()
            .ok_or_else(|| D::Error::custom("expected an object"))?;
        let key = fields
            .remove("clientRequestId")
            .ok_or_else(|| D::Error::missing_field("clientRequestId"))?;
        let client_request_id = serde_json::from_value(key).map_err(D::Error::custom)?;
        let input = serde_json::from_value(value).map_err(D::Error::custom)?;
        Ok(Self {
            input,
            client_request_id,
        })
    }
}

/// `attachment.prepare_upload` (v1 tools.ts:41-46 @916b5ccc1b2: `{upload, clientRequestId}`). The
/// upload is always the calling thread's: v1 has no target and neither does GOAT 2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachmentPrepareUploadArgs {
    pub upload: goat2_contracts::AttachmentUploadRequest,
    pub client_request_id: String,
}

/// `attachment.pending_list` (v1 `Tool.EmptyParams`, tools.ts:47-50).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachmentPendingListArgs {}

/// `attachment.discard` (v1 `AttachmentDeleteInput`, assets.ts:148-150).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachmentDiscardArgs {
    pub attachment_id: String,
}

/// `attachment.deliver`: files on this machine that go with the calling run's reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachmentDeliverArgs {
    /// Absolute paths, 1 to 8.
    pub paths: Vec<String>,
    pub client_request_id: String,
}

/// One attachment of `thread.send_attachments` (v1 `McpAttachmentInput`, toolkits/attachment/
/// input.ts: a chat image or file attachment without screenshot provenance). `blob` may be left
/// out, as in send_input; the host sends its own record of the upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpAttachmentInput {
    #[serde(rename = "type")]
    pub kind: goat2_contracts::ChatAttachmentTypeKnown,
    pub id: String,
    pub name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<goat2_contracts::BlobRef>,
    /// Optional echoed video metadata from upload/pending responses; ignored in favor of the
    /// host's own sniffed upload record.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "goat2_contracts::serde_util::safe_u64_opt"
    )]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

impl From<McpAttachmentInput> for goat2_contracts::ChatAttachment {
    fn from(v: McpAttachmentInput) -> Self {
        Self {
            kind: v.kind.into(),
            id: v.id,
            name: v.name,
            mime_type: v.mime_type,
            size_bytes: v.size_bytes,
            blob: v.blob,
            duration_ms: None,
            width: None,
            height: None,
        }
    }
}

/// Placement constraints for `host.status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostStatusPlacementArgs {
    #[serde(default)]
    pub provider_instance_id: Option<String>,
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
}

/// `host.status` (`goat_host_status`) arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostStatusArgs {
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub local: Option<bool>,
    #[serde(default)]
    pub placement: Option<HostStatusPlacementArgs>,
    /// Load, free memory and disk, and thread counts only.
    #[serde(default)]
    pub compact: Option<bool>,
}

/// `thread.send_attachments` (v1 tools.ts:73-93). An absent `threadId` targets the caller's own
/// thread; another local thread is admitted under the same rules as `thread.send`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadSendAttachmentsArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub message: Option<String>,
    pub attachments: Vec<McpAttachmentInput>,
    pub client_request_id: String,
}

/// `environment.settings_read` (`goat_environment_settings_read`) arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentSettingsReadArgs {
    #[serde(default)]
    pub keys: Option<Vec<String>>,
    #[serde(default)]
    pub host: Option<String>,
}

/// `environment.usage` (`goat_environment_usage`) arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentUsageArgs {
    #[serde(default)]
    pub window: Option<goat2_contracts::UsageLedgerWindow>,
    #[serde(default)]
    pub refresh: Option<bool>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub fleet: Option<bool>,
}

/// `environment.settings_update` (`goat_environment_settings_update`) arguments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentSettingsUpdateArgs {
    pub patch: serde_json::Map<String, serde_json::Value>,
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}

/// `provider.set_enabled` (`goat_provider_set_enabled`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderSetEnabledArgs {
    pub instance_id: String,
    pub enabled: bool,
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}

/// `provider.update` (`goat_provider_update`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderUpdateArgs {
    pub instance_id: String,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub code_mode: Option<goat2_contracts::ProviderCodeMode>,
    /// The account's name. Empty clears it.
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub paused: Option<bool>,
    /// The order the accounts of the instance's driver are tried in, whole. Empty clears it.
    #[serde(default)]
    pub account_order: Option<Vec<String>>,
    /// Aside only: whether Aside's goat2 MCP server acts as the running GOAT thread. Turning it on asks a person.
    #[serde(default)]
    pub share_active_thread_mcp: Option<bool>,
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}

/// provider.use (goat_provider_use) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderUseArgs {
    pub driver: String,
    pub instance_id: String,
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}

/// `provider.set_default` (`goat_provider_set_default`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderSetDefaultArgs {
    pub instance_id: String,
    #[serde(default)]
    pub model: Option<String>,
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}

/// `provider.check` (`goat_provider_check`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderCheckArgs {
    #[serde(default)]
    pub instance_id: Option<String>,
    #[serde(default)]
    pub refresh_models: Option<bool>,
    pub client_request_id: String,
    #[serde(default)]
    pub host: Option<String>,
}

/// `machine.status` (`goat_machine_status`) arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineStatusArgs {
    #[serde(default)]
    pub node_id: Option<String>,
}

/// `machine.connect` (`goat_machine_connect`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineConnectArgs {
    pub node_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub interest: Option<String>,
    pub client_request_id: String,
}

/// `machine.trust` (`goat_machine_trust`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineTrustArgs {
    pub pen_node_id: String,
    pub device_id: String,
    pub client_request_id: String,
}

/// `machine.forget` (`goat_machine_forget`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineForgetArgs {
    pub node_id: String,
    pub client_request_id: String,
}

/// `machine.cordon` (`goat_machine_cordon`) arguments. Pass `host` (a device id, Pen node id or unique
/// name) or `nodeId`; a bound remote machine cordons itself and reports it to every hub (#4438).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineCordonArgs {
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    pub client_request_id: String,
}

/// `machine.uncordon` (`goat_machine_uncordon`) arguments. Pass `host` (a device id, Pen node id or unique
/// name) or `nodeId`; a bound remote machine returns to active itself and reports it to every hub (#4438).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineUncordonArgs {
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    pub client_request_id: String,
}

/// `machine.drain` (`goat_machine_drain`) arguments. Pass `host` (a device id, Pen node id or unique
/// name) or `nodeId`; a bound remote machine drains itself and reports it to every hub (#4438).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineDrainArgs {
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    pub client_request_id: String,
}

/// `machine.complete_drain` (`goat_machine_complete_drain`) arguments. Pass `host` (a device id, Pen node id or unique
/// name) or `nodeId`; a bound remote machine finishes draining itself and reports it to every hub (#4438).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineCompleteDrainArgs {
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    pub client_request_id: String,
}

/// `machine.hide` / `machine.unhide` (`goat_machine_hide`, `goat_machine_unhide`) arguments: a bound
/// machine's device id (#4438).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineHideArgs {
    pub node_id: String,
    pub client_request_id: String,
}

/// `machine.decommission` (`goat_machine_decommission`, #4437) arguments: the machine (`host` or `nodeId`), the
/// decommission options, and `dryRun` (preview only), `confirm` (the machine's device id or name, required for a
/// real run) or `abort`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineDecommissionArgs {
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub mode: goat2_contracts::MachineDecommissionMode,
    #[serde(default)]
    pub wait_timeout_secs: Option<u64>,
    #[serde(default)]
    pub wipe: goat2_contracts::MachineDecommissionWipe,
    #[serde(default)]
    pub uninstall: Option<bool>,
    #[serde(default)]
    pub leave_mesh: Option<bool>,
    #[serde(default)]
    pub forget_across_fleet: Option<bool>,
    #[serde(default)]
    pub power_off: goat2_contracts::MachineDecommissionPowerOff,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub confirm: Option<String>,
    #[serde(default)]
    pub abort: bool,
    pub client_request_id: String,
}

impl MachineDecommissionArgs {
    /// The decommission options these arguments name (defaults for what they leave out).
    #[must_use]
    pub fn options(&self) -> goat2_contracts::MachineDecommissionOptions {
        let d = goat2_contracts::MachineDecommissionOptions::default();
        goat2_contracts::MachineDecommissionOptions {
            mode: self.mode,
            wait_timeout_secs: self.wait_timeout_secs.unwrap_or(d.wait_timeout_secs),
            wipe: self.wipe,
            uninstall: self.uninstall.unwrap_or(d.uninstall),
            leave_mesh: self.leave_mesh.unwrap_or(d.leave_mesh),
            forget_across_fleet: self.forget_across_fleet.unwrap_or(d.forget_across_fleet),
            power_off: self.power_off,
        }
    }
}

/// `machine.decommission_status` (`goat_machine_decommission_status`, #4437) arguments: one machine (`host` or
/// `nodeId`), or every decommission this host keeps when both are left out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineDecommissionStatusArgs {
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
}

/// `machine.placement` (`goat_machine_placement`) arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachinePlacementArgs {
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub provider_instance_id: Option<String>,
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub min_disk_bytes: Option<u64>,
    #[serde(default)]
    pub prefer_direct: Option<bool>,
}

/// `job.create`: a group for an outside client's launches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobCreateArgs {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<goat2_contracts::ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The client's name for its agent. Display only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub client_request_id: String,
}

/// `job.list`: the calling client's own jobs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobListArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<goat2_contracts::ExternalJobListState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// `job.read`: one of the calling client's jobs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobReadArgs {
    pub job_id: goat2_contracts::ExternalJobId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_cursor: Option<String>,
}

/// `job.stop_running`: interrupt what runs in one of the calling client's jobs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobStopRunningArgs {
    pub job_id: goat2_contracts::ExternalJobId,
    pub client_request_id: String,
}
