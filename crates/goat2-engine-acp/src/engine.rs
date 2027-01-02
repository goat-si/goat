//! The ACP engine: one agent process per thread, driven through Zed's `agent-client-protocol` crate.
//!
//! v1 sources (goat-si/goat origin/dev 916b5ccc):
//! - `packages/provider-acp/src/server/AcpSessionRuntime.ts`: spawn, `initialize` with client
//!   capabilities (:995-1009, notices always advertised), auth on -32000 (:1505-1555), session
//!   new/load/resume choice (:1557-1613), cancel with a 15 s wait (:117-120).
//! - `packages/provider-acp/src/server/adapter.ts`: prompt settle by stop reason (:6850-6925),
//!   permission requests through the flavor's disposition, elicitation forms, steering by a second
//!   prompt only for flavors with `steersWithPrompt` (:7788), otherwise the host interrupts and
//!   restarts (capabilities.ts `supportsSteeringByInterruptRestart`).
//! - `packages/provider-acp/src/server/acpAppContext.ts`: context the session has not seen goes in
//!   front of the next prompt; GOAT 2 sends `Instructions.first_message_preamble` and, for agents
//!   without a system prompt channel, `append_system_prompt` that way.
//! - Background work (v1 `deferredBackground.ts:13-233`, `adapter.ts:3880-3899,7874-8082`): a flavor
//!   with `defers_finalize_for_background_work` keeps the turn open after its prompt answers while
//!   background tasks or subagents run, finishes it a debounce after the work ends, finishes it at
//!   once on the agent's own wake turn, and with `preserve_runtime_on_settled_interrupt` ends it on
//!   interrupt without cancelling or restarting the agent. Post-settle wake frames are held for a
//!   continuation run and replayed before live output; a quiet window settles that run.
//!
//! Requests are built from `agent_client_protocol::v1::schema` types. Inbound traffic is taken as
//! `UntypedMessage` so v1's normalization (`normalize.rs`) and each flavor's fixes run on the JSON
//! before anything reads it, as v1 `effect-acp` does.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::{
    AuthenticateRequest, CancelNotification, ClientCapabilities, ContentBlock,
    FileSystemCapabilities, ImageContent, Implementation, InitializeRequest, LoadSessionRequest,
    NewSessionRequest, PromptRequest, ResumeSessionRequest, SetSessionModeRequest, SystemPrompt,
    TextContent,
};
use agent_client_protocol::{Agent, Client, Lines, Responder, UntypedMessage};
use async_trait::async_trait;
use futures::future::BoxFuture;
use goat2_contracts::{
    ChatAttachment, ChatAttachmentType, EngineRef, InputId, ItemId, ModelSelection,
    ProviderCapabilities, RequestId, RequestKind, RequestOutcome, ThreadId,
    ThreadTokenUsageSnapshot, TurnItem, TurnItemBody, TurnItemStatus,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineSession,
    RequestAnswer, SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SessionSpec, SteerResult, SteerStatus,
    TurnOutcome, TurnSettings, TurnStartResult, is_send_refused,
};
use serde_json::{Map, Value, json};
use tokio::io::AsyncBufReadExt;
use tokio::sync::{mpsc, oneshot, watch};

use crate::approval_identity::{self, Resolution};
use crate::elicitation::{ElicitationForm, parse_elicitation_form};
use crate::flavor::{
    AcpFlavor, AgentEnv, AuthFailure, AuthPolicy, BackgroundStatus, ConfigWrite, ExtAnswer,
    ExtRequest, FlavorEvent, IdleTurnSettlement, ModeContext, ModeWrite, ModelWrite,
    NativeElicitationForm, PromptAttachment, PromptContext, PromptError, ResumeMethod, StderrLine,
    StdoutLine, SubagentIdleWatch, TranscriptSettlementPolicy,
};
use crate::items::{TurnProjector, now_ms, rfc3339_ms, unfinished_stop_message, user_message_text};
use crate::mcp::McpBridgeCommand;
use crate::normalize::normalize_v1_session_update;
use crate::policy::{
    Disposition, PermissionChoice, RuntimePolicy, UnreadToolCalls, auto_accept_policy_request,
    mcp_tool_approval_elicitation_disposition, unread_tool_call_update,
};
use crate::process::{ChildProcess, Launch};
use crate::subagents::{SubagentTracker, ToolRoute, TurnRef};
use crate::wire::{
    InitializeInfo, ModeState, SessionSetup, config_option_id, parse_modes, select_values,
    str_field, text_field,
};

type Conn = agent_client_protocol::ConnectionTo<Agent>;

/// How [Shared::send_prompt] delivers a prompt.
#[derive(Default)]
struct PromptDelivery {
    /// Asked for a permit right before the write (P0-01.8).
    gate: Option<Arc<dyn SendGate>>,
    /// The run to announce with `TurnStarted`.
    run_id: Option<goat2_contracts::RunId>,
    /// The message's [AcpFlavor::prompt_replay_id].
    replay_id: Option<String>,
    /// The prompt of a running turn goes out again (shared_resend.rs).
    again: bool,
}

/// Why [Shared::send_prompt] did not send its prompt.
#[derive(Debug)]
enum PromptNotSent {
    /// The gate refused it: nothing was written (P0-01.8).
    Refused,
    /// GOAT stopped the turn before its prompt was written: nothing was written, and no
    /// TurnStarted was sent for it.
    Stopped,
    /// The connection ended while the prompt waited for its permit: nothing was written.
    NotWritten,
    /// The prompt could not be built or its write failed part way.
    Failed(String),
}

impl std::fmt::Display for PromptNotSent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused => f.write_str(SEND_REFUSED_MEMORY_WITHDRAWN),
            Self::Stopped => f.write_str("the turn was stopped before its prompt was sent"),
            Self::NotWritten => f.write_str("the agent process has ended"),
            Self::Failed(reason) => f.write_str(reason),
        }
    }
}

/// A gated prompt whose answer failed before the writer's verdict: what the writer said by
/// then (`try_recv` on its verdict). None when it was written (the failed answer settles it).
/// Only a writer that ended without writing it (its verdict dropped) or refused it proves that
/// nothing reached the agent; with no verdict yet the writer may be mid-write, and a write that
/// failed part way may have reached the agent: both are Unknown.
fn failed_before_verdict(
    verdict: Result<crate::send_gate::Sent, tokio::sync::oneshot::error::TryRecvError>,
) -> Option<PromptNotSent> {
    use tokio::sync::oneshot::error::TryRecvError;
    match verdict {
        Ok(crate::send_gate::Sent::Written) => None,
        Ok(crate::send_gate::Sent::Refused) => Some(PromptNotSent::Refused),
        Ok(crate::send_gate::Sent::Withdrawn) => Some(PromptNotSent::Stopped),
        Err(TryRecvError::Closed) => Some(PromptNotSent::NotWritten),
        Ok(crate::send_gate::Sent::WriteFailed) => Some(PromptNotSent::Failed(
            "the session/prompt write to the agent failed".into(),
        )),
        Err(TryRecvError::Empty) => Some(PromptNotSent::Failed(
            "the agent connection failed while the session/prompt was being written".into(),
        )),
    }
}
type ValueResponder = Responder<Value>;

/// Finds the saved file of an attachment (the host knows the thread folder; v1
/// `resolveAttachmentPath`).
pub type AttachmentResolver =
    Arc<dyn Fn(&ThreadId, &ChatAttachment) -> Option<PathBuf> + Send + Sync>;

/// Where a provider probe takes an agent's URL sign-in (v1 probe.ts:466-487 with a
/// `runtimeCoordinator`): the action is published and the answer is the person's consent. The
/// agent's `elicitation/create` stays open until the future answers; it ends with the probe.
pub type UrlAuthHandler = Arc<
    dyn Fn(crate::registry::contracts::AcpRegistryUrlAuthAction) -> BoxFuture<'static, bool>
        + Send
        + Sync,
>;

/// Default grace to wait for `session/prompt` to settle after `session/cancel` before
/// aborting the local prompt future and hard-terminating the wedged process group.
pub const DEFAULT_CANCEL_TIMEOUT: Duration = Duration::from_millis(2_500);

/// Timeouts (request/session_load from v1; cancel tightly bounded for instant Stop).
#[derive(Debug, Clone)]
pub struct AcpTimeouts {
    /// `initialize`, `authenticate`, `session/new`, mode and model writes.
    pub request: Duration,
    /// `session/load` (replays history; v1 90 s).
    pub session_load: Duration,
    /// How long `interrupt` waits for the prompt to settle after `session/cancel` (default 2.5 s).
    pub cancel: Duration,
}

impl Default for AcpTimeouts {
    fn default() -> Self {
        Self {
            request: Duration::from_secs(60),
            session_load: Duration::from_secs(90),
            cancel: DEFAULT_CANCEL_TIMEOUT,
        }
    }
}

/// v1 `ACP_DEFERRED_FINALIZE_DEBOUNCE` (deferredBackground.ts:45-47): Grok summaries can trail
/// hydrated tools by over two seconds.
pub const DEFERRED_FINALIZE_DEBOUNCE: Duration = Duration::from_millis(3000);
/// v1 Antigravity `postSettleCommandHold.timeout` (`AntigravityAdapterV2.ts:266-271`): agy
/// sometimes never reports a background command's end; a run held only for such commands ends
/// after this long without any update (30 minutes still leaves long commands room).
pub const BACKGROUND_COMMAND_HOLD: Duration = Duration::from_secs(30 * 60);

/// The ACP version `initialize` offers (v1 AcpSessionRuntime.ts:1427).
pub const OFFERED_PROTOCOL_VERSION: u16 = 2;

/// ACP spec (`InitializeResponse.protocolVersion`): if the agent answers a protocol version
/// higher than GOAT's offer (`OFFERED_PROTOCOL_VERSION`), GOAT does not support it and must
/// disconnect rather than continue the handshake.
pub(crate) fn unsupported_protocol_version(init: &InitializeInfo) -> Option<String> {
    let max = u64::from(OFFERED_PROTOCOL_VERSION);
    if init.protocol_version > max {
        Some(format!(
            "initialize: unsupported ACP protocol version {} (GOAT supports up to version {max})",
            init.protocol_version
        ))
    } else {
        None
    }
}

/// How many of a session's attachments its client file reader keeps serving (the newest).
const MAX_READABLE_ATTACHMENTS: usize = 1024;

/// Starts ACP agent processes for one flavor.
#[derive(Clone)]
pub struct AcpEngineFactory {
    flavor: Arc<dyn AcpFlavor>,
    resolver: Option<AttachmentResolver>,
    tool_output_sink: Option<goat2_engine_api::output_cap::ToolOutputSink>,
    /// The host's thread folders, for a session's client file reader to serve its thread's saved tool
    /// output.
    threads_dir: Option<PathBuf>,
    timeouts: AcpTimeouts,
    client_version: String,
    /// GOAT's stdio MCP bridge for agents that do not take HTTP MCP (see [crate::mcp]).
    mcp_bridge: Option<McpBridgeCommand>,
    /// A provider probe: never sign in when the agent asks (v1 probe.ts `authenticateOnAuthRequired: false`).
    probe: bool,
    /// The session is made for one answer, and this proves it ([crate::disposable]).
    disposable: Option<crate::disposable::DisposableOwner>,
    /// Suppress per-session/per-config-option instance notifications (used by `catalog_check`,
    /// which runs eager sign-in without `for_probe()` and notifies once on completion).
    suppress_instance_notifications: bool,
    /// Ephemeral read-only text generation: cancel permissions, decline elicitations, and refuse
    /// client fs/terminal/extension tool requests.
    text_generation: bool,
    /// Instance settings for [EngineFactory::probe] (see [crate::probe::ProbeConfig]).
    pub(crate) probe_config: Arc<crate::probe::ProbeConfig>,
    /// How long a deferred turn waits after its background work ended before it finishes.
    deferred_finalize: Duration,
    /// How long a run held only for native background commands may go without any update
    /// before it is ended anyway ([BACKGROUND_COMMAND_HOLD]).
    background_command_hold: Duration,
    /// Optional test override for [AcpFlavor::idle_turn_settlement] (`None` uses the flavor's).
    idle_turn_settlement: Option<Option<IdleTurnSettlement>>,
    /// Optional test override for [AcpFlavor::transcript_settlement] (`None` uses the flavor's).
    transcript_settlement: Option<Option<TranscriptSettlementPolicy>>,
    /// Optional test override for [AcpFlavor::subagent_idle_watch] (`None` uses the flavor's).
    subagent_idle_watch: Option<Option<SubagentIdleWatch>>,
    /// How long a probe waits for the model catalog and the command list (v1 probe.ts:500-516;
    /// [crate::probe::MODEL_ADVERTISEMENT_GRACE], [crate::probe::COMMAND_ADVERTISEMENT_GRACE]).
    pub(crate) advertisement_graces: (Duration, Duration),
    /// A probe's URL sign-in goes here (see [UrlAuthHandler]); without it a probe declines.
    url_auth: Option<UrlAuthHandler>,
    /// A provider sign-in, sign-out or sign-in method discovery on this process (see
    /// [crate::sign_in]). Used with [Self::for_probe]: no other sign-in runs.
    sign_in: Option<Arc<crate::sign_in::SignInRun>>,
    /// Sees each line written to the agent's stdin right after its write and flush (tests: what
    /// a gated write held when it went out, P0-01.8).
    write_hook: Option<WriteHook>,
    /// A native fork run ([EngineFactory::fork], src/engine/fork.rs): the handshake sends
    /// session/fork for its source instead of opening a session.
    fork: Option<Arc<fork::ForkRun>>,
    /// Set once an initialize of this agent advertised a session fork it can reopen
    /// ([crate::capabilities::native_fork_backed]); clones share it, so the factory's
    /// capabilities offer native fork only where the runtime backs it.
    fork_advertised: Arc<AtomicBool>,
    /// Set once such an initialize also forks at one of the agent's step messages
    /// ([AcpFlavor::forks_at_message]): the factory then offers a fork from a turn.
    turn_fork_advertised: Arc<AtomicBool>,
    /// The step message each finished turn of this factory's sessions ended on, for a fork from
    /// that turn (src/engine/fork.rs); clones share it.
    fork_points: Arc<fork::ForkPoints>,
    /// Sessions cleanly stopped by planned GOAT idle reclaim (src/engine/idle_resume.rs); clones
    /// share it so it survives `Actor::evict` while starting empty after a real host restart.
    idle_reclaimed: Arc<idle_resume::IdleReclaimedSessions>,
    /// What this factory's sessions were asking when their processes ended (src/engine/held_requests.rs).
    held_requests: Arc<held_requests::HeldRequests>,
    /// Whether GOAT controls this desktop now.
    desktop_control: Option<crate::computer_use::DesktopControlProbe>,
    /// Strict MCP-only sandbox allowlist (when started via `start_strict_mcp_session`).
    strict_mcp_only_tools: Option<Vec<String>>,
}

/// [AcpEngineFactory::with_write_hook].
pub type WriteHook = Arc<dyn Fn(&str) + Send + Sync>;

impl std::fmt::Debug for AcpEngineFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcpEngineFactory")
            .field("driver", &self.flavor.driver())
            .finish_non_exhaustive()
    }
}

struct UrlAttempt {
    id: String,
    turn_id: String,
}

enum Pending {
    Permission {
        responder: held_requests::Responders,
        options: Vec<Value>,
        /// The tool this approval showed, with the session its call belongs to (P2-B). Re-checked
        /// against the driver's record before an accept is sent.
        identity: Option<PermissionIdentity>,
        /// The command this approval showed, re-checked against `CallRecords` on accept (TOCTOU).
        shown_command: Option<PendingCommand>,
        /// Suppress `allow_always` / session-wide approval caching for GOAT screen tools,
        /// Code Mode runners, generic GOAT dispatchers (`goat_call`), and unavailable or
        /// truncated commands (Design P2-3).
        suppress_session: bool,
        /// The turn of an `execute` approval: accepting it opens client terminals (v1
        /// adapter.ts:5261-5269).
        execute_turn: Option<String>,
        /// The agent's own computer use, and whether the approval said that GOAT controls the desktop.
        computer: Option<bool>,
    },
    Elicitation {
        responder: held_requests::Responders,
        form: Option<QuestionForm>,
        /// Only an in-turn URL with a unique wire id may wait after explicit consent.
        url_attempt: Option<UrlAttempt>,
        /// Legacy `session/elicitation` methods answer with the response nested in `action`.
        nested: bool,
    },
    /// A flavor's extension request waiting for the person (see [ExtRequest::AskUser]).
    ExtQuestion {
        responder: held_requests::Responders,
        answer: ExtAnswer,
    },
}

/// The tool a pending approval showed (P2-B).
/// v1 `AcpClientPolicyGrants` (clientPolicy.ts:352-373).
#[derive(Default)]
struct ExecuteGrants {
    session: bool,
    turn: Option<String>,
}

struct PermissionIdentity {
    /// The session the call belongs to (a subagent's for its own calls).
    session: String,
    identity: crate::approval_identity::ToolIdentity,
    /// The driver's record held the call when the approval was raised.
    recorded: bool,
}

pub(super) struct PendingCommand {
    /// The session the call belongs to (a subagent's for its own calls).
    session: String,
    call_id: String,
    /// Constant-size digest of the command shown (or recorded) at approval open time.
    expected_digest: Option<approval_prompt::CommandDigest>,
    /// The driver's record held the call when the approval was raised.
    recorded: bool,
    /// The record had already evicted `rawInput` for size when the approval was raised.
    was_dropped_for_size: bool,
    /// `CallRecords` command mutation sequence observed when the approval opened.
    opened_mutation_seq: u64,
}

/// A question form: the generic mapping, or the flavor's own (v1 `extractElicitationForm`).
enum QuestionForm {
    Parsed(ElicitationForm),
    /// With the schema's `required` ids (v1 `withOptionalChoices`, `elicitationForm.ts:196-220`).
    Native(NativeElicitationForm, Vec<String>),
}

/// Tracks a refused, policy-denied, or user-declined tool permission in the active turn so an
/// immediate `stopReason: "end_turn"` with zero subsequent assistant text surfaces an honest
/// `Failed` / `Interrupted` outcome and cancels unsettled steers.
#[derive(Clone, Debug)]
struct PermissionDeclineState {
    assistant_seq_at_decline: u64,
    refusal_reason: Option<String>,
}

/// One accepted `steer()` batch tracked by its `session/prompt` sequence so steers already
/// consumed by the agent settle as `SteerStatus::Completed` mid-turn instead of being
/// retroactively cancelled on a later Stop (`TurnOutcome::Interrupted`).
struct PendingSteer {
    prompt_seq: u64,
    input_ids: Vec<InputId>,
    sent: bool,
    /// Set when a permission decline/refusal occurs on this steer's prompt without a subsequent
    /// assistant reply (`STEER-01`), so a superseded steer never settles as `Completed`.
    had_unresolved_decline: bool,
    /// A model step ended (ACP `usage_update`) after this steer was written: a reply after it
    /// comes from a step that has the steer.
    step_ended_after_send: bool,
    /// The steer was written while a model step was producing output (or a pre-steer tool was
    /// still executing), on an agent whose `usage_update` ends each step: until that step ends,
    /// its trailing text or delayed calls are not the agent reading the steer.
    needs_step_end: bool,
    /// Minimum `SteerSteps::step_index` whose completed tool-only step may prove this steer read.
    eligible_step: u64,
}

struct ActiveTurn {
    turn_id: String,
    continuation: bool,
    projector: TurnProjector,
    /// The latest prompt of this turn; an earlier prompt's answer no longer settles it.
    prompt_seq: u64,
    interrupted: bool,
    settled_tx: watch::Sender<bool>,
    /// The start's prompt while it may go out again.
    resend: shared_resend::ResendState,
    /// v1 `workAccepted`: the agent reported foreground work running during this turn.
    work_accepted: bool,
    /// The prompt answered while background work ran (v1 `promptSettled` with
    /// `deferFinalizeForBackgroundWork`): the turn finishes with this answer once the work ends.
    prompt_settled: Option<Result<Value, String>>,
    /// Bumped by every update during the deferral; a scheduled finalize runs only if current.
    finalize_generation: u64,
    /// When the deferred turn last saw an update (the background command hold counts from it).
    last_deferred_update: std::time::Instant,
    /// The background command hold timer runs for this turn ([BACKGROUND_COMMAND_HOLD]).
    background_hold_armed: bool,
    /// An interrupt of a settled prompt keeps the agent running (v1 settled soft interrupt).
    preserve_runtime: bool,
    /// Prompt blocks sent on negotiated ACP v2, so an echoed `user_message` / `user_message_chunk`
    /// is correlated and dropped (v1 adapter.ts:3911-3929, 7202-7204).
    outgoing_prompt: Option<Vec<Value>>,
    /// `messageId` of the echoed prompt already matched on this turn (v1 `consumedPromptMessageId`).
    consumed_prompt_message_id: Option<String>,
    /// True once an echoed prompt without a `messageId` was dropped for the current prompt.
    consumed_prompt_without_id: bool,
    /// ACP v2 `idempotencyKey` keyed by `prompt_seq` so retries of the same submission reuse the
    /// key while steers generate a distinct key.
    prompt_idempotency_key: Option<(u64, String)>,
    /// True after a prompt retry/restart: permits accepting a fresh `messageId` when the agent
    /// forgot the retried prompt's `idempotencyKey`.
    accept_fresh_message_id: bool,
    /// Active or completed non-failed native turn-holding schedule tool call ids (e.g. Antigravity
    /// `schedule`), which `agy` leaves `in_progress` until the timer fires.
    schedule_tool_calls: HashSet<String>,
    /// True once the turn observed a non-failed native schedule call or subsequent turn output
    /// after a steer; cleared on steer so an earlier schedule call does not cut off a newly
    /// steered turn before the agent responds.
    schedule_settle_ready: bool,
    /// Task ids of non-daemon native background commands still running in this turn; while
    /// non-empty, short schedule idle settlement waits for matching `Task id "<id>" finished`
    /// notices or `manage_task(kill)`.
    background_command_tasks: HashSet<String>,
    /// Entries of `background_command_tasks` keyed by their tool call id because the agent named
    /// no task: no report can match them, so they never hold a finished prompt open.
    unnamed_background_command_tasks: HashSet<String>,
    /// Only native background commands (GOAT 1 #3822) and watched launch batches hold the
    /// finished prompt open. Ordinary subagents finish with the turn on these flavors.
    background_only_deferral: bool,
    /// `manage_task(kill)` tool call ids already applied to `background_command_tasks`, so
    /// repeated terminal updates for the same call cannot pop an unrelated task.
    processed_task_kills: HashSet<String>,
    /// Bumped whenever the idle settlement watchdog is armed or cancelled.
    idle_generation: u64,
    /// Active idle settlement timer task (aborted when superseded or when the turn ends).
    idle_timer: Option<tokio::task::AbortHandle>,
    /// Baseline snapshot of the session transcript when this prompt started (`None` when the
    /// session has no inspectable transcript).
    transcript_baseline: Option<crate::agents::antigravity_transcript::TranscriptBaseline>,
    /// True once substantive output arrived for the current prompt, enabling fast-`DONE` polling
    /// once streaming goes quiet.
    transcript_settle_armed: bool,
    /// Bumped whenever the fast-`DONE` transcript watcher is armed or cancelled.
    transcript_generation: u64,
    /// Active fast-`DONE` transcript polling task (aborted when superseded or when the turn ends).
    transcript_timer: Option<tokio::task::AbortHandle>,
    /// Deduplication guard so `EngineEvent::TokenUsage` is emitted at most once per turn.
    token_usage_emitted: bool,
    /// Token usage pre-fetched from the session transcript off the async runtime before `finalize`.
    pending_token_usage: Option<ThreadTokenUsageSnapshot>,
    /// Local tasks waiting on `session/prompt` keyed by `prompt_seq`; completed entries are pruned
    /// on response and remaining entries are aborted immediately on hard cancel/finalize.
    prompt_aborts: Vec<(u64, tokio::task::AbortHandle)>,
    /// Prompt sequences (`prompt_seq`) whose `session/prompt` JSON-RPC response has not yet been
    /// observed on stdout (in wire order) or settled. An assistant reply can complete a sent steer
    /// only when no earlier prompt (`< steer.prompt_seq`) remains in flight, preventing stale
    /// chunks from an older prompt (even across out-of-order responses) from completing an unread
    /// newer steer.
    in_flight_prompts: BTreeSet<u64>,
    /// Prompt sequences (`prompt_seq`) that have been registered on this turn and have not yet
    /// passed `note_prompt_finished` (or `remove_pending_steer`). Unlike `in_flight_prompts`, this
    /// is never cleared early by the stdout RPC probe; unlike `prompt_aborts`, it is always
    /// inserted before `tokio::spawn` and cleared in `note_prompt_finished`, so fast settlement
    /// races can never leave a stale rollback target.
    active_prompts: BTreeSet<u64>,
    /// Prompt sequences (`prompt_seq`) proven to have completed cleanly (non-error, non-cancelled
    /// `session/prompt` response or settled `TurnOutcome::Done`). Required positive evidence for
    /// settling a steer as `SteerStatus::Completed` on `TurnOutcome::Done`, so an out-of-order
    /// error/cancelled prompt is never falsely marked `Completed`.
    succeeded_prompts: HashSet<u64>,
    /// In-flight `session/prompt` JSON-RPC request ids (`serde_json::to_string(raw_id)`) mapped to
    /// their `prompt_seq`, so the stdout reader updates `in_flight_prompts` / `succeeded_prompts`
    /// in strict wire order before dispatching subsequent `session/update` notifications.
    prompt_rpc_ids: HashMap<String, u64>,
    /// Unsettled steer batches accepted via `steer()` on this turn; settled mid-turn as
    /// `SteerStatus::Completed` once consumed by the agent, or on turn settlement for any
    /// remaining unread steers.
    steered_inputs: Vec<PendingSteer>,
    /// Most recent refused/denied/declined tool permission on the current prompt.
    permission_decline: Option<PermissionDeclineState>,
    /// The agent's latest step `messageId` on this turn's message or thought chunks (recorded in
    /// [Shared::fork_points] for a fork from this turn).
    last_message_id: Option<String>,
    /// Model-step state for steered prompts ([SteerSteps]).
    steps: SteerSteps,
}

impl Drop for ActiveTurn {
    fn drop(&mut self) {
        self.abort_prompts();
        if let Some(timer) = self.idle_timer.take() {
            timer.abort();
        }
        if let Some(timer) = self.transcript_timer.take() {
            timer.abort();
        }
    }
}

#[derive(Default)]
struct State {
    turn: Option<ActiveTurn>,
    wake: Option<HeldWake>,
    stopped_wake_quarantine: bool,
    turn_counter: u64,
    prompt_counter: u64,
    request_counter: u64,
    ordinal: u32,
    pending: HashMap<String, Pending>,
    /// What the person saw of the requests in [Self::pending] that can be asked again
    /// ([held_requests]).
    asked: Vec<held_requests::HeldRequest>,
    /// Requests of the session's last process that the agent has not asked again yet.
    held: Vec<held_requests::HeldRequest>,
    /// Requests that were open when their turn failed: they are asked again if the process ends now.
    unresolved: Vec<held_requests::HeldRequest>,
    unresolved_since: Option<std::time::Instant>,
    /// Answers given before the agent asked again, by request key.
    repeated_answers: Vec<(String, RequestAnswer)>,
    /// The three lists changed since the journal was written.
    journal_stale: bool,
    /// The turn whose finished run waits for a single subagent ([deferred_work]).
    solo_child_hold: Option<String>,
    /// The turn that was told the agent and GOAT use the desktop at once.
    desktop_notice_turn: Option<String>,
    /// Steers being taken back, by prompt ([interject]).
    withdrawing: HashMap<u64, oneshot::Sender<bool>>,
    /// The keys of the questions this turn asked, answered ones included.
    question_keys: HashSet<String>,
    url_completions: url_completion::UrlCompletions,
    modes: Option<ModeState>,
    config_options: Vec<Value>,
    /// The last provider retry reported: its turn and attempt.
    provider_retry: Option<(String, u32)>,
    setup: SessionSetup,
    /// Text that goes in front of the next prompt (preamble, instructions without a system channel).
    preamble: Option<String>,
    /// One-shot neutral clarification for the first non-slash prompt after a planned Antigravity
    /// idle-reclaim resume; carries no GOAT memory and never triggers `session_gate`.
    idle_reclaim_clarification: Option<String>,
    /// Pending wire-notice filter armed at handshake and bound to the resumed turn's `turn_id`.
    pending_suppress_false_restart_notice: bool,
    /// The exact `turn_id` carrying `idle_reclaim_clarification`, for which spurious
    /// `"stopped due to server restart"` wire notices are suppressed (automatically inactive for
    /// every subsequent turn without needing cleanup in settlement paths).
    suppress_false_restart_notice_turn_id: Option<String>,
    /// The agent opened its session without GOAT's tools (src/engine/mcp_ready.rs); the first turn it
    /// reports on says so once.
    goat_tools_missing: bool,
    runtime_mode: Option<goat2_contracts::RuntimeMode>,
    interaction_mode: Option<goat2_contracts::ProviderInteractionMode>,
    /// GOAT's last full-access mode write: (the mode the session was in before, the mode written).
    /// Leaving full access while the session is still in the written mode takes it back
    /// ([ModeContext::before_full_access]).
    full_access_write: Option<(String, String)>,
    /// GOAT's last plan-mode write: (the mode the session was in before, the plan mode written).
    /// Leaving plan mode while the session is still in the written plan mode restores the prior mode.
    before_plan_write: Option<(String, String)>,
    /// The whole selection last written (model options such as reasoning effort included); any
    /// change (model or options) is written again.
    model_selection: Option<ModelSelection>,
    /// The latest `available_commands_update` list (probes read it; v1 probe.ts:470-476).
    available_commands: Option<Vec<Value>>,
    /// Agent-native subagents (see [crate::subagents]).
    subagents: SubagentTracker,
    /// The subagent idle watch of this session runs (see `shared_subagent_idle`).
    subagent_idle_watch: bool,
    /// A `config_option_update` arrived; it replaces the setup response's options even when it
    /// is handled first (v1 probe.ts:545-547 prefers the update).
    config_options_from_update: bool,
    /// Tool calls with an update the driver could not read (see [UnreadToolCalls]).
    unread_tool_calls: UnreadToolCalls,
    /// Every tool call's raw updates, before the flavor rewrites them
    /// ([crate::approval_identity::CallRecords]).
    call_records: crate::approval_identity::CallRecords,
    /// Highest cumulative token usage emitted for this session so far, keeping cumulative
    /// counters monotonic even once a long session's transcript exceeds the 8 MiB tail window.
    last_token_usage: Option<ThreadTokenUsageSnapshot>,
    /// The session's context window as the agent last reported it (ACP `usage_update.size`).
    context_size: Option<u64>,
    /// Latest confirmed active model id from either `config_option_update` or a completed
    /// `session/set_model` / `session/set_config_option` write (authoritative for per-session
    /// context-limit lookup).
    confirmed_model: Option<String>,
    /// A turn start is in flight ([AcpSession::start_turn_with]).
    starting: bool,
    /// The host stopped the start in flight before its turn was known (`interrupt("")`): the
    /// turn is not registered, or its prompt is withdrawn before it is written.
    starting_stopped: bool,
    /// Native background commands still running after their run ended
    /// (src/engine/outliving.rs): the process is kept for them.
    outliving_commands: outliving::OutlivingCommands,
    /// ACP v2 `session/resume` activation & held live-update state machine.
    v2_resume: v2_resume::V2ResumeState,
    /// Latest ACP `quota/status` / `quota/status_update` snapshot (updated idempotently).
    quota_snapshot: Option<quota::QuotaSnapshot>,
    /// Monotonic counter of inbound `session/update` notifications for rewind cursor ordering.
    update_seq: u64,
    /// Recorded ACP v2 cursor IDs mapped to their `update_seq` for `session/rewind` pruning.
    cursor_sequences: HashMap<String, u64>,
    /// Active background work items reported by ACP v2 `state.background` updates.
    v2_background_work: Vec<rewind::BackgroundWorkItem>,
}

struct HeldWake {
    key: String,
    buffer: crate::wake::WakeBuffer,
    offered: bool,
    last_generic_frame: Option<std::time::Instant>,
    new_generic_cycle: bool,
    generic_replacements: u8,
}

impl Shared {
    /// The session state. A poisoned lock panics at the calling line.
    #[track_caller]
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("state")
    }
}

struct Shared {
    flavor: Arc<dyn AcpFlavor>,
    /// [EngineSession::set_goat_turn] of the newest turn.
    goat_turn: Mutex<Option<String>>,
    provider_instance_key: String,
    thread_id: ThreadId,
    provider_instance_id: goat2_contracts::ProviderInstanceId,
    provider_catalog_epoch: u64,
    events: mpsc::UnboundedSender<EngineEvent>,
    state: Mutex<State>,
    wake_gate: Mutex<()>,
    policy: Mutex<RuntimePolicy>,
    session_id: OnceLock<String>,
    init: OnceLock<InitializeInfo>,
    conn: OnceLock<Conn>,
    child: tokio::sync::Mutex<Option<ChildProcess>>,
    /// The agent's process group, set once it is spawned (the stderr hook must already point
    /// at this state).
    pgid: OnceLock<i32>,
    /// Kills the agent's group without the `child` lock (a task holding it may be waiting).
    killer: OnceLock<crate::process::GroupKiller>,
    /// Why the flavor ended the connection ([StdoutLine::Fail]); reported with handshake errors.
    transport_failure: Mutex<Option<String>>,
    /// Set synchronously before emitting `TurnFinished` whenever the session must be recycled for
    /// the next turn (and by `terminate`), so `AcpSession::is_exited()` flips immediately without
    /// waiting for async child shutdown.
    closing: AtomicBool,
    /// True once `stop`, `force_stop`, or the connection exit task owns teardown (single-owner
    /// gate so `Exited` is never emitted before the child process is reaped).
    stopping: AtomicBool,
    /// Signalled once the single teardown owner finishes reaping the child and calling `on_exit`.
    teardown_done: watch::Sender<bool>,
    /// Set when a `Force` stop arrives so an in-flight graceful `session/close` drain interrupts
    /// immediately and finishes within the force-stop budget.
    force_requested: AtomicBool,
    force_stop_notify: tokio::sync::Notify,
    /// `mcpServers` and `additionalDirectories` sent when opening this session, preserved for
    /// ACP v2 `-32602` full-replay `session/resume` recovery.
    setup_mcp_servers: Mutex<Vec<agent_client_protocol::v1::schema::McpServer>>,
    setup_additional_directories: Mutex<Vec<PathBuf>>,
    /// True while `session/load` is in flight; all non-metadata `session/update` replay frames
    /// are dropped before touching projector, call records, or subagents.
    loading_session: AtomicBool,
    /// True once the first `session/prompt` turn has been installed on this session; suppresses
    /// pre-turn `session/load` replay chunks from polluting session state.
    any_turn_started: AtomicBool,
    exited: AtomicBool,
    timeouts: AcpTimeouts,
    resolver: Option<AttachmentResolver>,
    /// The saved files of this session's attachments, the only GOAT files a flavor's client file
    /// reader serves beside the thread's folder (v1 `attachmentsDir`, AntigravityAdapterV2.ts:
    /// 154-155, held uploads only; GOAT 2's `blobs/` also holds message bodies and tool output).
    attachment_files: Mutex<Vec<PathBuf>>,
    /// Host-resolved read-only skill root directories (e.g. `<dataDir>/builtin-skills`,
    /// `<dataDir>/skills`, user skill roots) served through `fs/read_text_file` without relaxing
    /// `RuntimePolicy.extra_roots` write confinement. The thread's saved tool output is served the
    /// same way.
    skill_read_roots: Vec<PathBuf>,
    shutdown_tx: Mutex<Option<oneshot::Sender<()>>>,
    /// Bumped when the agent advertises commands or config options (probes wait on it).
    advertised: watch::Sender<u64>,
    /// A provider probe (see [AcpEngineFactory::for_probe]).
    probe: bool,
    /// Suppress per-step instance notifications (see [AcpEngineFactory::suppressing_instance_notifications]).
    suppress_instance_notifications: bool,
    /// Ephemeral read-only text generation (see [AcpEngineFactory::for_text_generation]).
    text_generation: bool,
    /// A probe's URL sign-ins go here (see [AcpEngineFactory::with_url_auth]).
    url_auth: Option<UrlAuthHandler>,
    /// Sign-ins waiting for consent; aborted when the agent exits or the session is dropped,
    /// as v1's probe scope interrupts `requestUrlAuthentication` (its cleanup drops the action).
    url_auth_waits: Mutex<Vec<tokio::task::AbortHandle>>,
    /// The sanitized stderr tail of an agent that exited (the process is gone by then).
    last_stderr: Mutex<String>,
    /// The reaped exit status of an agent that exited (e.g. `exit status: 1`), kept so a
    /// concurrent `initialize` / handshake failure surfaces why the process exited (#48917).
    last_exit: Mutex<Option<String>>,
    /// GOAT's MCP endpoint served over this connection, when the agent took it that way.
    mcp_over_acp: OnceLock<Arc<crate::mcp_over_acp::McpOverAcp>>,
    /// The environment the agent process runs with (v1 `watchPromptOutcome` reads it).
    agent_env: AgentEnv,
    /// The agent's client terminals, for flavors that use them (see [crate::client_terminals]).
    terminals: Option<crate::client_terminals::ClientTerminals>,
    /// Approved `execute` permissions that open client terminals under an asking policy.
    execute_grants: Mutex<ExecuteGrants>,
    deferred_finalize: Duration,
    background_command_hold: Duration,
    idle_turn_settlement: Option<IdleTurnSettlement>,
    transcript_settlement: Option<TranscriptSettlementPolicy>,
    subagent_idle_watch: Option<SubagentIdleWatch>,
    cwd: String,
    /// The workspace's canonical path and folder identity, pinned when the session started: a
    /// read row's image is read below it without resolving the path again, and only while the
    /// folder there is still the pinned one (items::workspace_read_image).
    workspace_root: Option<goat2_engine_api::tool_media::PinnedRoot>,
    /// The agent program the session launched (v1 Grok runs `grok inspect` with it).
    program: PathBuf,
    /// The session's GOAT MCP token and the instance's private home, kept out of MCP rows.
    tool_redaction: Arc<crate::tool_redaction::ToolRedaction>,
    /// Opaque redactable external MCP secrets scrubbed from handshake errors and exit reasons.
    extra_secrets: Vec<String>,
    /// Fresh per engine launch: the turn counter restarts with each launch, and a relaunch on
    /// the same resumed session must not reuse an earlier launch's turn and item ids.
    launch_nonce: String,
    /// P0-01.8: requests whose write carries GOAT memory, by JSON-RPC id ([crate::send_gate]).
    gated: Arc<crate::send_gate::GatedRequests>,
    /// P0-01.8: the gate of the session's instructions ([EngineFactory::start_gated]): their
    /// session/new, load or resume, and the first prompt when they go in front of it.
    session_gate: Option<Arc<dyn SendGate>>,
    /// P0-01.8: a gate refused a write of this session (nothing was written).
    send_refused: AtomicBool,
    /// Optional staleness monitor checked by `EngineSession::program_status`.
    program_status_check: Option<Arc<dyn Fn() -> goat2_engine_api::ProgramStatus + Send + Sync>>,
    /// Strict MCP-only sandbox allowlist (when started via `start_strict_mcp_session`).
    strict_mcp_only_tools: Option<Vec<String>>,
    /// The factory's fork points ([AcpEngineFactory::fork_points]).
    fork_points: Arc<fork::ForkPoints>,
    /// The factory's planned idle-reclaim registry ([AcpEngineFactory::idle_reclaimed]).
    idle_reclaimed: Arc<idle_resume::IdleReclaimedSessions>,
    /// The factory's requests of ended processes ([AcpEngineFactory::held_requests]).
    held_requests: Arc<held_requests::HeldRequests>,
    read_interjects: Mutex<interject::ReadInterjects>,
    /// Whether GOAT controls this desktop now ([AcpEngineFactory::with_desktop_control_probe]).
    desktop_control: Option<crate::computer_use::DesktopControlProbe>,
}

impl Drop for Shared {
    fn drop(&mut self) {
        abort_url_auth_waits(&self.url_auth_waits);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdleOutcome {
    Done,
    SilenceTimeout(Duration),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IdlePlan {
    delay: Duration,
    outcome: IdleOutcome,
}

struct HandshakeFailure {
    error: EngineError,
    retryable: bool,
}

mod answer_limit;
pub(crate) mod approval_prompt;
mod shared_account;
mod shared_prompt;
mod shared_questions;
mod shared_requests;
mod shared_resend;
mod shared_retry;
mod shared_rpc;
mod shared_settle;
mod shared_subagent_idle;
mod shared_teardown;

/// The session controller handed to the host.
pub struct AcpSession {
    shared: Arc<Shared>,
}

pub struct StartedAcp {
    pub session: AcpSession,
    pub events: mpsc::UnboundedReceiver<EngineEvent>,
    pub engine_ref: EngineRef,
}

mod factory;
mod factory_handshake;
mod factory_start;
mod fork;
mod held_requests;
mod idle;
mod idle_resume;
mod interject;
mod launch;
mod mcp_ready;
mod outliving;
mod prompt_usage;
pub(crate) mod quota;
pub(crate) mod rewind;
mod session;
mod session_engine;
mod signin;
mod slash_defuse;
mod step_boundary;
mod support;
#[cfg(test)]
mod test_support;
mod turn;
mod url_completion;
mod v2_resume;
pub(crate) mod wire_safety;

pub use quota::QuotaSnapshot;
pub use rewind::{BackgroundWorkItem, RewindOutcome};

use idle::*;
use launch::*;
pub(crate) use launch::{AUTH_REQUIRED_PREFIX, StartFailure, launch_for};
pub use launch::{GOAT_ACP_BRIDGE_CALL_HINT, GOAT_ACP_TOOL_FALLBACK};
use signin::*;
use step_boundary::SteerSteps;
pub use support::prompt_id_of;
pub(crate) use support::read_frame;
use support::*;
use turn::*;

#[cfg(test)]
mod external_mcp_redaction_tests;
#[cfg(test)]
mod outliving_tests;
#[cfg(test)]
mod prompt_usage_tests;
#[cfg(test)]
mod protocol_v2_tests;
#[cfg(test)]
mod question_handoff_tests;
#[cfg(test)]
mod skill_prompt_tests;
#[cfg(test)]
mod url_completion_tests;
#[cfg(test)]
mod workspace_trust_tests;
