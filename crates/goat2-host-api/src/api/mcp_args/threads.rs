use goat2_contracts::{RunId, ThreadId};
use serde::{Deserialize, Serialize};

/// `thread.set_model`: change an existing thread's model and/or reasoning options (e.g.
/// `thought_level`, `reasoningEffort`, `effort`) while keeping its conversation and worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadSetModelArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub model_selection: crate::api::mcp_model_target::ThreadModelSelectionPatch,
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
    /// A key left out is false ([crate::api::mcp_call_args]).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::api::mcp_call_args::read_capability_ceiling"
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
        deserialize_with = "crate::api::mcp_model_target::read_launch_model_selection"
    )]
    pub model_selection: Option<crate::api::mcp_model_target::LaunchModelSelection>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportOutcome {
    Succeeded,
    Failed,
    Blocked,
    Cancelled,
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
