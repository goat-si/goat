//! The Claude driver: one `claude` process per thread, driven over the stream-json control
//! protocol (`goat2-engine-api` `EngineFactory`/`EngineSession`).
//!
//! Behaviour lifted from GOAT v1 (origin/dev 916b5ccc), cited at each rule:
//! - boot: initialize with the appended system prompt (the SDK sends `systemPrompt.append` as
//!   initialize `appendSystemPrompt`; v1 `ClaudeAdapterV2.ts:719-735`), 5 minute boot deadline, then
//!   the GOAT MCP server through `mcp_set_servers` with a 90 second deadline, so the credential
//!   stays out of argv and the environment (`ClaudeAgentSdkQueryRunner.ts:75-76,500-540`).
//! - turns: one root user frame per turn with a uuid (`ClaudeUserMessage.ts`); Claude has no native
//!   turn ids, so turn ids are synthetic `turn:<uuid>` (`ClaudeTurnCursor.ts:3-4`).
//! - steering: an extra user frame with `priority:"next"` and its own uuid; Claude's
//!   `command_lifecycle` / echo is the acceptance evidence, and a result that arrives while a
//!   steer is still queued is held until the steer's own result (`ClaudeAdapterV2.ts:9899-10061`,
//!   `ClaudeSteerLifecycle.ts`, `ClaudePromptFrames.ts:41-84`).
//! - interrupt: only the active turn; the `interrupt` control (10 s), then the CLI is closed and
//!   the turn settles as interrupted when it exits. A CLI that does not confirm within the stop
//!   deadline leaves the turn open and the interrupt fails (`ClaudeAdapterV2.ts:9755-9818`,
//!   `ClaudeStopTeardown.ts`, `CLAUDE_STOP_CONFIRM_TIMEOUT_MS`).
//! - exit: one idempotent settlement closes open requests, settles the active turn, ends retained
//!   background subagents (interrupted when stopping, failed otherwise; v1
//!   `endSubagentCallsOfClosedQuery`), reaps the process group, then reports `Exited`.
//! - `can_use_tool`: AskUserQuestion becomes a `user_input_request`, ExitPlanMode a proposed plan
//!   plus a denial, the removal check under bypass a denial, everything else an approval
//!   (`ClaudeAdapterV2.ts:8241-8520`, `ClaudeApproval.ts`).
//! - result status and failure text: `ClaudeResultFailure.ts`; sign-in failures as
//!   `claudeSignedOutMessage` (`provider/Drivers/ClaudeHome.ts:131-140`).
//! - model and runtime mode: a model change uses `set_model` on the live process; a runtime mode
//!   change reopens the session with `--resume` (v1 keys the query on its permission policy,
//!   `claudeRuntimeQueryPolicyKey`, and declares no runtime-mode switch in session).
//! - P0-01.8 (GOAT 1 #3973), the host's send gate: the session's instructions (with frozen
//!   `<goat_memory>`) reach Claude only in the stdin `initialize` request, at the first start and
//!   at every reopen (argv carries none of them); a turn's memory (recall, brief notes) only in its
//!   user frame. Both go through the writer task under a [SendGate] permit taken right before the
//!   write and dropped after its flush; ungated lines (control answers, interrupts, steers) are
//!   never held up by a gated line waiting for its permit. A refusal writes nothing: a start ends
//!   `NotAllowed(SEND_REFUSED_MEMORY_WITHDRAWN)`, a turn (or the reopen it needs) is `Declined`
//!   with it. Steers stay ungated: the host never puts memory in one. Continuations write
//!   nothing to Claude (a wake turn Claude already runs), so they have nothing to gate.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    AssistantMessagePhase, ChatAttachment, ChatAttachmentType, ContentStreamKind, EngineDriver,
    EngineItemLocator, EngineRef, InputId, ItemId, MessageId, NativeItemRef, NativeRefStrength,
    PlanId, ProviderCapabilities, ProviderInstanceId, ProviderProbeResult, ProviderUsageSnapshot,
    ProviderUsageWindow, RequestId, RequestKind, RequestOutcome, SubagentOrigin, ThreadId,
    TurnItem, TurnItemBody, TurnItemStatus,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineSession,
    ExternalMcpTransport, ProbeOptions, ProbeOutcome, ProbeUsageUpdate, ProviderTarget,
    RequestAnswer, ResolvedExternalMcpServer, SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SendPermit,
    SendRefused, SessionSpec, SteerResult, SteerStatus, TerminalLaunch, ToolRedaction, TurnOutcome,
    TurnSettings, TurnStartResult, is_send_refused,
};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Notify, mpsc, oneshot};

use crate::items;
use crate::launch::{
    CompiledModel, LaunchOptions, LaunchRequest, PermissionMode, SessionIdentity, SubagentPolicy,
    build_launch,
};
use crate::process::{ChildProcess, StderrTail, group_rss_bytes_of};
use crate::protocol::{self, Inbound};
use crate::usage::{self, UsageSample};
use crate::util;

/// v1 `ClaudeBackgroundWorkBlocksQueryReplacementError` message (ClaudeQueryRunnerErrors.ts:66).
const BACKGROUND_WORK_BLOCKS_REOPEN: &str = "Claude is still running background agents or commands, and this model or setting change would end them. Wait for them to finish, or press Stop, then send the message again.";

mod factory;
mod io;
mod requests;
mod results;
mod scheduled_tasks;
mod subagent_trace;
mod ui_request;
#[cfg(test)]
mod ui_request_tests;

use factory::*;
pub use factory::{
    AttachmentResolver, AttachmentsDir, ClaudeEngineFactory, ClaudeEngineOptions, FrameHook,
    WriteHook, instance_launch,
};
pub(crate) use io::MAX_RECORD_BYTES;
use io::*;
use requests::*;
pub use results::signed_out_message;
use results::*;
use scheduled_tasks::ScheduledTasks;
use subagent_trace::*;
use ui_request::*;

/// v1 `ProviderDriverKind` slug for Claude.
pub const DRIVER: &str = "claudeAgent";

/// Maximum idle-pin window for non-process-bound background work (`#49438` parity: 4 hours).
/// Claude's own background commands and subagents end with the CLI process, so they remain pinned
/// even beyond this cap while live.
pub const MAX_IDLE_PIN: Duration = Duration::from_secs(4 * 60 * 60);

/// Tool-name prefix of GOAT 1's computer-use MCP server `cua-driver` (ClaudeAdapterV2.ts:747).
const CUA_MCP_TOOL_PREFIX: &str = "mcp__cua-driver__";

/// The quiet system line for a turn Claude began on its own after background work finished.
const WAKE_TEXT: &str = "Claude continued after background work finished.";

/// One live question, approval, MCP elicitation, or interactive CLI UI request, keyed by request id.
#[derive(Debug)]
enum Pending {
    Approval {
        tool_name: String,
        tool_use_id: String,
        input: Value,
        suggestions: Option<Value>,
    },
    Question {
        tool_use_id: String,
        input: Value,
    },
    Elicitation {
        mode: String,
        schema: Value,
    },
    ElicitationForm {
        schema: Value,
    },
    UiRequest {
        kind: UiRequestKind,
        _timeout: Option<AbortOnDrop>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SteerPhase {
    Sent,
    Queued,
    Consumed,
}

/// One steer in the running turn.
#[derive(Debug, Clone)]
struct Steer {
    phase: SteerPhase,
    input_ids: Vec<InputId>,
    /// `steer` answered Accepted; later outcomes go out as `SteerUpdated`.
    accepted: bool,
    completed_sent: bool,
}

#[derive(Debug, Clone)]
struct ToolCall {
    name: String,
    input: Value,
    /// Set once the call went out as a running item (`ItemStarted`): its ordinal and start time,
    /// which the completion keeps.
    started: Option<(u32, String)>,
}

#[derive(Debug)]
struct Turn {
    id: String,
    /// The root prompt reached Claude's stdin; only then does an exit settle the turn.
    confirmed: bool,
    interrupted: bool,
    /// A steer was sent into this turn (v1 `steeredTurns`).
    steered: bool,
    steers: HashMap<String, Steer>,
    tools: HashMap<String, ToolCall>,
    /// The latest assistant text: commentary if more follows, the final answer at the result.
    held_text: Option<(String, String)>,
    /// Next content-block index per assistant message id.
    blocks: HashMap<String, u32>,
    /// Message id of the message being streamed.
    stream_message: Option<String>,
    /// The thinking title last streamed, with its block's item id.
    thinking_title: Option<(String, String)>,
    /// The root message whose usage the meter follows and its usage so far (v1 `streamUsage`);
    /// the usage is cleared by a compaction.
    stream_usage: Option<(String, Option<Value>)>,
    cache_miss_cause: Option<String>,
    // Late snapshots of previous messages must not roll the meter back.
    measured_messages: std::collections::HashSet<String>,
    /// The last context measurement emitted (v1 `lastContextUsage`).
    last_usage: Option<UsageSample>,
    /// Where Claude compacts for this turn's model (v1 `autoCompactWindow`).
    auto_compact_window: Option<u64>,
    /// Claude's result, held while the answer to an interrupt of this turn is pending; that
    /// answer decides whether the result is a completion or the interrupt.
    held_for_interrupt: Option<Value>,
    saw_text: bool,
    auth_failure: bool,
    billing_failure: bool,
    usage_limit: bool,
    usage_limit_reset_at: Option<String>,
    usage_limit_emitted: bool,
    held_result: Option<Value>,
    /// A result Claude sent before a queued steer ran; the turn continues.
    absorbed_result: bool,
    /// The turn's own prompt uuid, and whether Claude has started it (`command_lifecycle`
    /// `started` or a uuid echo). A result that comes while a lifecycle CLI still holds the prompt
    /// queued is a background wake Claude ran first, not this turn's end.
    prompt_uuid: Option<String>,
    prompt_started: bool,
    /// The run the host started this turn for (`TurnSettings.run_id`), echoed once in
    /// `EngineEvent::TurnStarted` before any other event of the turn.
    run_id: Option<goat2_contracts::RunId>,
    started_reported: bool,
    /// Repeated identical tool calls of this turn (a stuck loop): one warning notice per streak.
    call_guard: goat2_engine_api::IdenticalCallTracker,
}

/// Whether this CLI reports `command_lifecycle` for prompts (2.1.332 does, right after reading
/// the root prompt and before `system:init`; 2.1.111 never does).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lifecycle {
    Unknown,
    Reported,
    Absent,
}

/// A background subagent whose launch Claude acknowledged, with the turn that started it.
#[derive(Debug, Clone)]
struct BackgroundSubagent {
    call: ToolCall,
    turn_id: String,
}

/// A background wake: Claude's own turn after background work finished (v1 wake turns,
/// ClaudeAdapterV2.ts:2543-2610), buffered while no GOAT turn runs.
#[derive(Debug)]
struct Wake {
    /// The continuation key offered to the host.
    key: String,
    /// Its frames so far, replayed into the GOAT turn that runs it.
    frames: Vec<Value>,
}

impl Turn {
    /// A new turn. `prompt_uuid` is the prompt GOAT wrote (None for a continuation of a turn
    /// Claude began on its own, which counts as started).
    fn new(
        id: String,
        auto_compact_window: Option<u64>,
        prompt_uuid: Option<String>,
        run_id: Option<goat2_contracts::RunId>,
    ) -> Self {
        Self {
            id,
            confirmed: prompt_uuid.is_none(),
            interrupted: false,
            steered: false,
            steers: HashMap::new(),
            tools: HashMap::new(),
            held_text: None,
            blocks: HashMap::new(),
            stream_message: None,
            thinking_title: None,
            stream_usage: None,
            cache_miss_cause: None,
            measured_messages: Default::default(),
            last_usage: None,
            auto_compact_window,
            held_for_interrupt: None,
            saw_text: false,
            auth_failure: false,
            billing_failure: false,
            usage_limit: false,
            usage_limit_reset_at: None,
            usage_limit_emitted: false,
            held_result: None,
            absorbed_result: false,
            prompt_started: prompt_uuid.is_none(),
            prompt_uuid,
            run_id,
            started_reported: false,
            call_guard: goat2_engine_api::IdenticalCallTracker::default(),
        }
    }
}

#[derive(Debug)]
struct State {
    session_id: String,
    model: CompiledModel,
    permission_mode: PermissionMode,
    /// The launch args pin the permission mode (v1 folds `--permission-mode`).
    pinned_mode: Option<PermissionMode>,
    turn: Option<Turn>,
    pending: HashMap<String, Pending>,
    /// Steer acknowledgements waiting for `command_lifecycle`.
    steer_waiters: HashMap<String, oneshot::Sender<Result<(), String>>>,
    /// Whether this CLI reports `command_lifecycle`; without it every steer is declined.
    lifecycle: Lifecycle,
    /// Subagent tool_use id per Claude task id.
    tasks: HashMap<String, String>,
    /// Background subagents, kept past their turn until `task_notification` or exit
    /// (v1 `sessionSubagentsByTaskId`, `ClaudeAdapterV2.ts:2572-2574`).
    async_subagents: HashMap<String, BackgroundSubagent>,
    /// Background shell commands Claude runs (v1 local_bash roster, ClaudeBackgroundTasks.ts).
    background_commands: std::collections::BTreeSet<String>,
    /// Process-bound scheduled/cron tasks active in this Claude CLI session.
    scheduled_tasks: ScheduledTasks,
    /// Subagent tasks Claude started and has not finished, by task id, whatever order the launch
    /// acknowledgement, root result and notification arrive in (v1 sessionSubagentsByTaskId).
    live_subagent_tasks: std::collections::BTreeSet<String>,
    /// Subagent tasks already finished; a late task_started for one does not revive it.
    finished_subagent_tasks: std::collections::BTreeSet<String>,
    /// Bounded live activity traces per Claude native subagent (`tool_use_id`), used for
    /// `read_subagent_detail` and duration/model projection.
    subagent_traces: HashMap<String, SubagentTrace>,
    ordinal: u32,
    exited: bool,
    shutting_down: bool,
    /// The process is being stopped on purpose (interrupt or shutdown).
    stopping: bool,
    /// The last turn Claude settled with its own result (a start whose write is acknowledged after
    /// that still answers Accepted).
    last_finished: Option<String>,
    /// The finished turn Claude's next `prompt_suggestion` line belongs to.
    suggestion_turn: prompt_suggestion::SuggestionTurn,
    /// The interrupt control in flight: request id and the turn it stops.
    interrupt_request: Option<(String, String)>,
    /// Why the process is going away when it is not the CLI's own doing.
    exit_hint: Option<String>,
    /// A turn Claude started on its own while no GOAT turn ran (a background wake), held until
    /// the host runs it as a continuation.
    wake: Option<Wake>,
    /// Buffered wake frames are being replayed: they decide nothing about the CLI itself.
    replaying: bool,
    /// The `--settings` object from the launch arguments.
    launch_settings: Map<String, Value>,
    /// The running turn's prompt effort (v1 `promptEffort`, `ultrathink`): its prompt and steers
    /// carry it as a prefix (ClaudeAdapterV2.ts:9351-9353, 9949-9957).
    prompt_effort: Option<String>,
    /// Context windows Claude reported per API model id (v1 `createClaudeReportedContext`).
    reported_windows: HashMap<String, u64>,
    /// Claude's own auto-memory writes per turn, undone with the turn by `rewind_files`
    /// ([crate::auto_memory]).
    auto_memory: crate::auto_memory::Journal,
    /// Bounded prompt-cache miss telemetry records observed in this session (Claude `2.1.346+`).
    cache_misses: VecDeque<crate::usage::CacheMissTelemetry>,
    /// Bounded recent `message_id`s whose cache-miss diagnostic has already been recorded so
    /// `stream_event(message_start)` + `assistant` snapshots do not double-count.
    cache_miss_seen_ids: VecDeque<String>,
}

struct Inner {
    options: ClaudeEngineOptions,
    launch: LaunchOptions,
    thread_id: ThreadId,
    provider_instance_id: String,
    cwd: String,
    mcp_url: String,
    mcp_token: String,
    /// `SessionSpec.native_subagent_limit` (the thread's goatclaw limit; 0 for a bot).
    subagent_limit: Option<u32>,
    external_mcp_servers: Vec<ResolvedExternalMcpServer>,
    vault_fence: Option<goat2_engine_api::vault_fence::FenceRequest>,
    extra_secret_needles: Vec<String>,
    tool_redaction: ToolRedaction,
    append_system_prompt: Option<String>,
    /// Ask Claude for a next-prompt suggestion after each turn (`initialize.promptSuggestions`,
    /// [goat2_engine_api::SessionSpec::prompt_suggestions]).
    prompt_suggestions: bool,
    /// P0-01.8: the gate of a session whose instructions carry frozen memory
    /// ([EngineFactory::start_gated]); every write of those instructions (each `initialize`)
    /// goes through it.
    session_gate: Option<Arc<dyn SendGate>>,
    /// `CLAUDE_CONFIG_DIR` came from the provider instance: its path stays out of messages.
    home_from_instance: bool,
    /// Shared per-instance probed scoped limit names & cached windows.
    usage_cache: ClaudeUsageCache,
    /// Shared per-instance canonical->wire model routes (Bedrock / Vertex).
    model_routes: ClaudeModelRoutes,
    /// Shared per-instance failure latch for `precomputeCompactionEnabled`.
    pre_compaction_latch: Arc<crate::pre_compaction::PreCompactionLatch>,
    /// Strict MCP-only sandbox allowlist (when started via `start_strict_mcp_session`).
    strict_mcp_only_tools: Option<Vec<String>>,
    /// Bot API confinement: zero tools, no MCP registration, and every control request declined.
    bot_api_confined: bool,
    state: Mutex<State>,
    events: mpsc::UnboundedSender<EngineEvent>,
    controls: Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>,
    writer: Mutex<Option<mpsc::UnboundedSender<Outgoing>>>,
    process: tokio::sync::Mutex<Option<Process>>,
    stderr: Mutex<Option<StderrSource>>,
    /// Woken whenever the active turn settles.
    settled: Notify,
    /// Woken when the CLI shows whether it reports `command_lifecycle`.
    lifecycle_known: Notify,
    /// Held while a stdout frame is checked against the current generation and applied, and by
    /// every generation change, so an old process's frame never lands in a newer session.
    frame_gate: Mutex<()>,
    /// Held for the whole of an interrupt and of a turn start, so no turn starts on a process an
    /// interrupt is closing.
    stop_gate: tokio::sync::Mutex<()>,
    generation: AtomicU64,
    next_request: AtomicU64,
    pgid: AtomicU32,
}

/// A started Claude session (one thread).
pub struct ClaudeSession {
    inner: Arc<Inner>,
}

impl ClaudeSession {
    /// Prompt-cache miss telemetry records observed in this Claude session (bounded ring buffer,
    /// deduplicated by non-empty `message_id`).
    pub fn cache_miss_telemetry(&self) -> Vec<crate::usage::CacheMissTelemetry> {
        let state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        state.cache_misses.iter().cloned().collect()
    }

    /// Whether this live Claude process still has background commands, async subagents, live
    /// subagent tasks, or a held wake turn running inside it.
    pub fn has_pending_background_work(&self) -> bool {
        self.inner.has_pending_background_work()
    }

    /// Claude's background commands and subagents are bound to the CLI process lifetime and die
    /// when the process exits (`#49438` parity).
    pub fn background_tasks_end_with_process(&self) -> bool {
        true
    }

    /// `#49438` parity: idle cleanup must keep a Claude session pinned while process-bound
    /// background work is still running, even past the 4-hour `max_idle_pin` cap, because closing
    /// the process would kill work that ends with it.
    pub fn should_defer_idle_cleanup(
        &self,
        idle_pin_elapsed: Duration,
        max_idle_pin: Duration,
    ) -> bool {
        if !self.has_pending_background_work() {
            return false;
        }
        self.background_tasks_end_with_process() || idle_pin_elapsed < max_idle_pin
    }

    /// Non-chat `control_request` (`stop_task`, public Claude `2.1.337` / SDK `0.3.337`):
    /// stops a running background task by `task_id` without injecting a chat message.
    pub async fn stop_task(&self, task_id: &str) -> Result<Value, EngineError> {
        let task_id = task_id.trim();
        if task_id.is_empty() {
            return Err(EngineError::Unavailable("task_id must not be empty".into()));
        }
        let response = self
            .inner
            .control(
                protocol::stop_task_request(task_id),
                self.inner.options.control_timeout,
            )
            .await
            .map_err(EngineError::Transport)?;
        Ok(self.inner.redact_control_response(response))
    }

    /// Non-chat `control_request` (`rewind_files`, public Claude `2.1.337` / SDK `0.3.337`):
    /// rewinds workspace files to the checkpoint at `user_message_id` (optionally `dry_run`).
    ///
    /// Claude's rewind leaves its own auto-memory files alone (they live outside the workspace), so
    /// the auto-memory writes of the rewound turns (the one `user_message_id` started and every
    /// later one) are undone here once Claude accepted the rewind ([crate::auto_memory]); with
    /// `dry_run` they are only counted. The answer carries the counts as `goatAutoMemory` when the
    /// session traced that turn.
    pub async fn rewind_files(
        &self,
        user_message_id: &str,
        dry_run: Option<bool>,
    ) -> Result<Value, EngineError> {
        let user_message_id = user_message_id.trim();
        if user_message_id.is_empty() {
            return Err(EngineError::Unavailable(
                "user_message_id must not be empty".into(),
            ));
        }
        let response = self
            .inner
            .control(
                protocol::rewind_files_request(user_message_id, dry_run),
                self.inner.options.control_timeout,
            )
            .await
            .map_err(EngineError::Transport)?;
        let mut response = self.inner.redact_control_response(response);
        // Memory changes only once Claude said it rewound; anything else is a count.
        let rewound = dry_run != Some(true)
            && response.get("canRewind").and_then(Value::as_bool) == Some(true);
        let plan = self
            .inner
            .state
            .lock()
            .ok()
            .and_then(|state| state.auto_memory.plan(user_message_id));
        if let Some((dir, files)) = plan {
            let settled = tokio::task::spawn_blocking(move || {
                crate::auto_memory::apply(&dir, &files, !rewound)
            })
            .await;
            let (summary, settled) = settled.unwrap_or_default();
            // Settled files are forgotten; a kept one (changed since, or a write failed) stays, so
            // a later rewind tries it again.
            if rewound && let Ok(mut state) = self.inner.state.lock() {
                state
                    .auto_memory
                    .forget_settled_from(user_message_id, &settled);
            }
            if let Some(object) = response.as_object_mut() {
                object.insert("goatAutoMemory".into(), summary.to_json(!rewound));
            }
        }
        Ok(response)
    }

    /// Non-chat `control_request` (`get_context_usage`, public Claude `2.1.337` / SDK `0.3.337`):
    /// queries the CLI's current context-window breakdown (`summary` or `full`).
    pub async fn get_context_usage(
        &self,
        detail: Option<protocol::ContextUsageDetail>,
    ) -> Result<Value, EngineError> {
        let response = self
            .inner
            .control(
                protocol::get_context_usage_request(detail),
                self.inner.options.control_timeout,
            )
            .await
            .map_err(EngineError::Transport)?;
        Ok(self.inner.redact_control_response(response))
    }

    /// Non-chat `control_request` (`set_proactivity_level`): defensively gated undocumented /
    /// internal Claude `2.1.337` CLI extension (absent from published
    /// `@anthropic-ai/claude-agent-sdk@0.3.337`). Unsupported CLI rejections map cleanly to
    /// [EngineError::Unsupported] without tearing down the live session.
    pub async fn set_proactivity_level(
        &self,
        level: &str,
        offer_bypass: Option<bool>,
    ) -> Result<Value, EngineError> {
        let level = level.trim();
        if level.is_empty() {
            return Err(EngineError::Unavailable(
                "proactivity level must not be empty".into(),
            ));
        }
        let _gate = self.inner.stop_gate.lock().await;
        match self
            .inner
            .control(
                protocol::set_proactivity_level_request(level, offer_bypass),
                self.inner.options.control_timeout,
            )
            .await
        {
            Ok(response) => Ok(self.inner.redact_control_response(response)),
            Err(error) if is_unsupported_control_error(&error) => {
                Err(EngineError::Unsupported(error))
            }
            Err(error) => {
                self.inner.abandon_if_unconfirmed(&error).await;
                Err(EngineError::Transport(error))
            }
        }
    }
}

fn is_unsupported_control_error(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("unsupported control request subtype")
        || lower.contains("unknown control request subtype")
        || lower.contains("unknown subtype")
        || lower.contains("not supported")
        || lower.contains("unrecognized")
}

/// How a Claude session is opened. Strict MCP keeps an allow-list. Bot API confinement has
/// zero tools and zero MCP servers, and stays resumable.
#[derive(Clone, Debug)]
enum ClaudeOpenMode {
    Normal,
    StrictMcp(Vec<String>),
    BotApiConfined,
}

async fn start_session(
    options: ClaudeEngineOptions,
    spec: SessionSpec,
    usage_cache: ClaudeUsageCache,
    model_routes: ClaudeModelRoutes,
    pre_compaction_latch: Arc<crate::pre_compaction::PreCompactionLatch>,
    session_gate: Option<Arc<dyn SendGate>>,
) -> Result<EngineHandle, EngineError> {
    start_session_with_mode(
        options,
        spec,
        usage_cache,
        model_routes,
        pre_compaction_latch,
        session_gate,
        ClaudeOpenMode::Normal,
    )
    .await
}

async fn start_session_with_strict(
    options: ClaudeEngineOptions,
    spec: SessionSpec,
    usage_cache: ClaudeUsageCache,
    model_routes: ClaudeModelRoutes,
    pre_compaction_latch: Arc<crate::pre_compaction::PreCompactionLatch>,
    session_gate: Option<Arc<dyn SendGate>>,
    strict_mcp_only_tools: Vec<String>,
) -> Result<EngineHandle, EngineError> {
    start_session_with_mode(
        options,
        spec,
        usage_cache,
        model_routes,
        pre_compaction_latch,
        session_gate,
        ClaudeOpenMode::StrictMcp(strict_mcp_only_tools),
    )
    .await
}

async fn start_session_bot_api(
    options: ClaudeEngineOptions,
    spec: SessionSpec,
    usage_cache: ClaudeUsageCache,
    model_routes: ClaudeModelRoutes,
    pre_compaction_latch: Arc<crate::pre_compaction::PreCompactionLatch>,
    session_gate: Option<Arc<dyn SendGate>>,
) -> Result<EngineHandle, EngineError> {
    start_session_with_mode(
        options,
        spec,
        usage_cache,
        model_routes,
        pre_compaction_latch,
        session_gate,
        ClaudeOpenMode::BotApiConfined,
    )
    .await
}

async fn start_session_with_mode(
    options: ClaudeEngineOptions,
    spec: SessionSpec,
    usage_cache: ClaudeUsageCache,
    model_routes: ClaudeModelRoutes,
    pre_compaction_latch: Arc<crate::pre_compaction::PreCompactionLatch>,
    session_gate: Option<Arc<dyn SendGate>>,
    mode: ClaudeOpenMode,
) -> Result<EngineHandle, EngineError> {
    let (session, events, engine_ref) = start_session_parts_with_mode(
        options,
        spec,
        usage_cache,
        model_routes,
        pre_compaction_latch,
        session_gate,
        mode,
    )
    .await?;
    Ok(EngineHandle {
        session: Box::new(session),
        events,
        engine_ref,
    })
}

async fn start_session_parts(
    options: ClaudeEngineOptions,
    spec: SessionSpec,
    usage_cache: ClaudeUsageCache,
    model_routes: ClaudeModelRoutes,
    pre_compaction_latch: Arc<crate::pre_compaction::PreCompactionLatch>,
    session_gate: Option<Arc<dyn SendGate>>,
) -> Result<
    (
        ClaudeSession,
        mpsc::UnboundedReceiver<EngineEvent>,
        EngineRef,
    ),
    EngineError,
> {
    start_session_parts_with_mode(
        options,
        spec,
        usage_cache,
        model_routes,
        pre_compaction_latch,
        session_gate,
        ClaudeOpenMode::Normal,
    )
    .await
}

async fn start_session_parts_with_mode(
    options: ClaudeEngineOptions,
    spec: SessionSpec,
    usage_cache: ClaudeUsageCache,
    model_routes: ClaudeModelRoutes,
    pre_compaction_latch: Arc<crate::pre_compaction::PreCompactionLatch>,
    session_gate: Option<Arc<dyn SendGate>>,
    mode: ClaudeOpenMode,
) -> Result<
    (
        ClaudeSession,
        mpsc::UnboundedReceiver<EngineEvent>,
        EngineRef,
    ),
    EngineError,
> {
    let (strict_mcp_only_tools, bot_api_confined) = match mode {
        ClaudeOpenMode::Normal => (None, false),
        ClaudeOpenMode::StrictMcp(tools) => (Some(tools), false),
        ClaudeOpenMode::BotApiConfined => (None, true),
    };
    let (mut launch, home_from_instance) = instance_launch(&options.launch, spec.instance.as_ref());
    // Host-resolved allowlisted skill/capability env vars go before instance overrides so an
    // explicit instance env still wins if configured, while secrets are never passed.
    let skill_env = if bot_api_confined {
        Vec::new()
    } else {
        spec.skills.safe_env()
    };
    if !skill_env.is_empty() {
        launch.env.splice(0..0, skill_env);
    }
    for path in spec.engine.additional_workspace_roots.iter().flatten() {
        launch
            .launch_args
            .extend(["--add-dir".to_owned(), path.clone()]);
    }
    // Expose readable host-resolved skill directories to Claude Code via `--add-dir`, and mark
    // EVERY added skill directory outside `cwd` as read-only so an agent cannot silently mutate
    // host-global or user-global skills in AutoAcceptEdits/Auto modes (consistent with
    // `options.attachments_dir` below).
    let cwd_path = std::path::Path::new(&spec.engine.cwd);
    if !bot_api_confined {
        for dir in &spec.skills.skill_dirs {
            if dir.is_dir() && !dir.starts_with(cwd_path) {
                launch
                    .launch_args
                    .extend(["--add-dir".to_string(), dir.to_string_lossy().into_owned()]);
                if !launch.read_only_dirs.iter().any(|d| d == dir) {
                    launch.read_only_dirs.push(dir.clone());
                }
            }
        }
        for path in [
            spec.skills.screen_code_skill_path.as_deref(),
            spec.skills.browser_skill_path.as_deref(),
            spec.skills.computer_use_skill_path.as_deref(),
            spec.skills.phone_use_skill_path.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(dir) = path.parent()
                && !launch.read_only_dirs.iter().any(|d| d == dir)
            {
                launch.read_only_dirs.push(dir.to_path_buf());
            }
        }
    }
    // v1 order: the cwd, the attachments folder, then the launch arguments' own folders.
    // A confined launch ignores launch arguments, and does not add the attachments folder.
    if !bot_api_confined
        && let Some(dir) = options
            .attachments_dir
            .as_ref()
            .and_then(|find| find(&spec.thread_id))
    {
        launch.launch_args.splice(
            0..0,
            ["--add-dir".to_string(), dir.to_string_lossy().into_owned()],
        );
        launch.read_only_dirs.push(dir);
    }
    let identity = match &spec.resume {
        Some(reference) if reference.driver == EngineDriver::ClaudeAgent => {
            SessionIdentity::Resume(reference.id.clone())
        }
        Some(reference) => {
            return Err(EngineError::StartFailed(format!(
                "cannot resume a {} session with the Claude driver",
                reference.driver.driver_kind()
            )));
        }
        None => SessionIdentity::New(util::uuid()),
    };
    // `#49420` parity: keep Claude's task list keyed to the GOAT thread across `/clear`
    // (migrating any pre-pinning session-keyed task directory on resume).
    if let SessionIdentity::Resume(resumed_id) = &identity {
        let _ = crate::launch::adopt_session_task_list(
            &launch.env,
            &spec.engine.cwd,
            spec.thread_id.as_str(),
            resumed_id,
        );
    }
    let task_list_id = crate::launch::claude_task_list_id(&launch.env, spec.thread_id.as_str());
    launch.env.push((
        crate::launch::CLAUDE_TASK_LIST_ID_ENV.to_owned(),
        task_list_id,
    ));
    let provider_instance_id = spec
        .instance
        .as_ref()
        .map(|target| target.instance_id.to_string())
        .unwrap_or_else(|| spec.engine.provider_instance_id.to_string());
    let mut model = CompiledModel::compile(&spec.engine.model_selection);
    apply_instance_model_route(&model_routes, &provider_instance_id, &mut model);
    let permission_mode = if bot_api_confined {
        PermissionMode::Default
    } else {
        PermissionMode::for_modes(
            spec.engine.runtime_mode,
            spec.engine.interaction_mode.clone(),
        )
    };
    let (events, events_rx) = mpsc::unbounded_channel();
    let mut extra_secret_needles: Vec<String> = spec
        .external_mcp_servers
        .iter()
        .flat_map(ResolvedExternalMcpServer::redactable_secret_values)
        .map(str::to_owned)
        .collect();
    // Native skill paths may be sent to Claude for earlier user-only skills. Treat the
    // instance home as sensitive in all diagnostic and tool-output redaction paths.
    if home_from_instance
        && let Some((_, home)) = launch
            .env
            .iter()
            .rev()
            .find(|(name, _)| name == "CLAUDE_CONFIG_DIR")
        && !home.is_empty()
    {
        extra_secret_needles.push(home.clone());
        if let Ok(real) = std::fs::canonicalize(home) {
            extra_secret_needles.push(real.to_string_lossy().into_owned());
        }
    }
    extra_secret_needles.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    extra_secret_needles.dedup();
    let tool_redaction = ToolRedaction::new(&spec.mcp.bearer_token, None)
        .with_extra_secrets(extra_secret_needles.iter().map(String::as_str));
    let inner = Arc::new(Inner {
        options,
        launch,
        thread_id: spec.thread_id.clone(),
        provider_instance_id,
        cwd: spec.engine.cwd.clone(),
        mcp_url: spec.mcp.url.clone(),
        mcp_token: spec.mcp.bearer_token.clone(),
        subagent_limit: if bot_api_confined {
            Some(0)
        } else {
            spec.native_subagent_limit
        },
        external_mcp_servers: if bot_api_confined {
            Vec::new()
        } else {
            spec.external_mcp_servers.clone()
        },
        vault_fence: spec.vault_fence.clone(),
        extra_secret_needles,
        tool_redaction,
        home_from_instance,
        usage_cache,
        model_routes,
        pre_compaction_latch,
        prompt_suggestions: spec.prompt_suggestions
            && strict_mcp_only_tools.is_none()
            && !bot_api_confined,
        strict_mcp_only_tools,
        bot_api_confined,
        append_system_prompt: spec.instructions.as_ref().and_then(|i| {
            let parts: Vec<&str> = [
                i.append_system_prompt.as_deref(),
                i.first_message_preamble.as_deref(),
            ]
            .into_iter()
            .flatten()
            .filter(|text| !text.is_empty())
            .collect();
            (!parts.is_empty()).then(|| parts.join("\n\n"))
        }),
        session_gate,
        state: Mutex::new(State {
            session_id: identity.id().to_string(),
            model: model.clone(),
            permission_mode,
            pinned_mode: None,
            turn: None,
            pending: HashMap::new(),
            steer_waiters: HashMap::new(),
            lifecycle: Lifecycle::Unknown,
            tasks: HashMap::new(),
            async_subagents: HashMap::new(),
            background_commands: std::collections::BTreeSet::new(),
            scheduled_tasks: ScheduledTasks::default(),
            live_subagent_tasks: std::collections::BTreeSet::new(),
            finished_subagent_tasks: std::collections::BTreeSet::new(),
            subagent_traces: HashMap::new(),
            ordinal: 0,
            exited: false,
            shutting_down: false,
            stopping: false,
            interrupt_request: None,
            last_finished: None,
            suggestion_turn: Default::default(),
            exit_hint: None,
            wake: None,
            replaying: false,
            launch_settings: Map::new(),
            prompt_effort: None,
            reported_windows: HashMap::new(),
            auto_memory: crate::auto_memory::Journal::default(),
            cache_misses: VecDeque::new(),
            cache_miss_seen_ids: VecDeque::new(),
        }),
        events,
        controls: Mutex::new(HashMap::new()),
        writer: Mutex::new(None),
        process: tokio::sync::Mutex::new(None),
        stderr: Mutex::new(None),
        settled: Notify::new(),
        lifecycle_known: Notify::new(),
        frame_gate: Mutex::new(()),
        stop_gate: tokio::sync::Mutex::new(()),
        generation: AtomicU64::new(0),
        next_request: AtomicU64::new(0),
        pgid: AtomicU32::new(0),
    });
    if let Err(error) = inner.spawn(&identity, &model, permission_mode).await {
        inner.kill_process().await;
        // P0-01.8: the gate refused the instructions; nothing carrying them was written.
        if is_send_refused(&error) {
            return Err(EngineError::NotAllowed(error));
        }
        return Err(EngineError::StartFailed(error));
    }
    Ok((
        ClaudeSession {
            inner: Arc::clone(&inner),
        },
        events_rx,
        EngineRef {
            driver: EngineDriver::ClaudeAgent,
            id: identity.id().to_string(),
        },
    ))
}

mod inner_control;
mod inner_messages;
mod inner_process;
mod inner_start;
mod inner_system;
mod inner_turns;
mod prompt_suggestion;

mod session;

#[cfg(test)]
mod api_retry_tests;
#[cfg(all(test, unix))]
mod auto_memory_rewind_tests;
#[cfg(test)]
mod bot_api_confinement_tests;
#[cfg(test)]
mod claude_5_6_tests;
#[cfg(test)]
mod external_mcp_tests;
#[cfg(test)]
mod parity_2026_12_06_tests;
#[cfg(all(test, unix))]
mod pre_compaction_tests;
#[cfg(test)]
mod subagent_trace_tests;
#[cfg(test)]
mod tool_redaction_tests;

#[cfg(test)]
mod cache_miss_tests;
