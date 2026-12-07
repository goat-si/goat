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

use std::collections::{HashMap, HashSet};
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
    ProviderCapabilities, ProviderRequestKind, RequestId, RequestKind, RequestOutcome, ThreadId,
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
    StdoutLine, TranscriptSettlementPolicy,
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

/// Why [Shared::send_prompt] did not send its prompt.
#[derive(Debug)]
enum PromptNotSent {
    /// The gate refused it: nothing was written (P0-01.8).
    Refused,
    /// The connection ended while the prompt waited for its permit: nothing was written.
    NotWritten,
    /// The prompt could not be built or its write failed part way.
    Failed(String),
}

impl std::fmt::Display for PromptNotSent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused => f.write_str(SEND_REFUSED_MEMORY_WITHDRAWN),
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
    timeouts: AcpTimeouts,
    client_version: String,
    /// GOAT's stdio MCP bridge for agents that do not take HTTP MCP (see [crate::mcp]).
    mcp_bridge: Option<McpBridgeCommand>,
    /// A provider probe: never sign in when the agent asks (v1 probe.ts `authenticateOnAuthRequired: false`).
    probe: bool,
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
}

/// [AcpEngineFactory::with_write_hook].
pub type WriteHook = Arc<dyn Fn(&str) + Send + Sync>;

impl AcpEngineFactory {
    pub fn new(flavor: Arc<dyn AcpFlavor>) -> Self {
        Self {
            flavor,
            resolver: None,
            timeouts: AcpTimeouts::default(),
            client_version: env!("CARGO_PKG_VERSION").to_owned(),
            mcp_bridge: McpBridgeCommand::locate(),
            probe: false,
            suppress_instance_notifications: false,
            text_generation: false,
            probe_config: Arc::default(),
            deferred_finalize: DEFERRED_FINALIZE_DEBOUNCE,
            background_command_hold: BACKGROUND_COMMAND_HOLD,
            idle_turn_settlement: None,
            transcript_settlement: None,
            advertisement_graces: (
                crate::probe::MODEL_ADVERTISEMENT_GRACE,
                crate::probe::COMMAND_ADVERTISEMENT_GRACE,
            ),
            url_auth: None,
            sign_in: None,
            write_hook: None,
        }
    }

    /// Call `hook` with every line right after it was written and flushed to the agent (tests).
    pub fn with_write_hook(mut self, hook: WriteHook) -> Self {
        self.write_hook = Some(hook);
        self
    }

    /// Return a clone whose disposable sessions keep eager sign-in (`probe = false`) while
    /// suppressing per-step instance notifications (e.g. `catalog_check` notifies once at the end).
    pub(crate) fn suppressing_instance_notifications(&self) -> Self {
        let mut copy = self.clone();
        copy.suppress_instance_notifications = true;
        copy
    }

    /// Run `run` right after `initialize` (v1 provider-acp-registry auth.ts: the sign-in runtime).
    pub fn with_sign_in(mut self, run: Arc<crate::sign_in::SignInRun>) -> Self {
        self.sign_in = Some(run);
        self
    }

    /// Probes hand an agent's URL sign-in to `handler` and answer the agent with its consent
    /// (v1 probe.ts:466-487). Sessions keep their own sign-in path.
    pub fn with_url_auth(mut self, handler: UrlAuthHandler) -> Self {
        self.url_auth = Some(handler);
        self
    }

    /// Use this debounce instead of [DEFERRED_FINALIZE_DEBOUNCE] (tests).
    pub fn with_deferred_finalize(mut self, debounce: Duration) -> Self {
        self.deferred_finalize = debounce;
        self
    }

    /// Use this hold instead of [BACKGROUND_COMMAND_HOLD] (tests).
    pub fn with_background_command_hold(mut self, hold: Duration) -> Self {
        self.background_command_hold = hold;
        self
    }

    /// Override [AcpFlavor::idle_turn_settlement] (tests).
    pub fn with_idle_turn_settlement(mut self, policy: Option<IdleTurnSettlement>) -> Self {
        self.idle_turn_settlement = Some(policy);
        self
    }

    /// Override [AcpFlavor::transcript_settlement] (tests).
    pub fn with_transcript_settlement(
        mut self,
        policy: Option<TranscriptSettlementPolicy>,
    ) -> Self {
        self.transcript_settlement = Some(policy);
        self
    }

    /// Use these advertisement waits instead of v1's (tests: a wait far longer than the probe
    /// deadline shows the deadline bounds it, round 7 part 8a.3).
    pub fn with_advertisement_graces(mut self, models: Duration, commands: Duration) -> Self {
        self.advertisement_graces = (models, commands);
        self
    }

    /// The factory for provider probes (see [crate::probe]): session setup that answers
    /// "authentication required" fails instead of signing in.
    pub fn for_probe(mut self) -> Self {
        self.probe = true;
        self
    }

    /// Ephemeral read-only text generation (see [crate::text_generation]): never triggers
    /// interactive sign-in and immediately denies all permission, elicitation, and client tool
    /// requests.
    pub(crate) fn for_text_generation(mut self) -> Self {
        self.probe = true;
        self.text_generation = true;
        self
    }

    /// Use this bridge command instead of [McpBridgeCommand::locate].
    pub fn with_mcp_bridge(mut self, bridge: McpBridgeCommand) -> Self {
        self.mcp_bridge = Some(bridge);
        self
    }

    /// No stdio bridge: agents that need it fail to start (tests of the fail-closed path).
    pub fn without_mcp_bridge(mut self) -> Self {
        self.mcp_bridge = None;
        self
    }

    pub fn with_attachment_resolver(mut self, resolver: AttachmentResolver) -> Self {
        self.resolver = Some(resolver);
        self
    }

    pub fn with_timeouts(mut self, timeouts: AcpTimeouts) -> Self {
        self.timeouts = timeouts;
        self
    }

    pub fn flavor(&self) -> &Arc<dyn AcpFlavor> {
        &self.flavor
    }

    /// This factory as `target` runs it: the flavor's [AcpFlavor::with_target] (private home,
    /// per-instance credentials, Antigravity auth config), else this factory unchanged. Sessions
    /// and probes both go through it.
    pub fn for_target(
        &self,
        target: Option<&goat2_engine_api::ProviderTarget>,
    ) -> Result<std::borrow::Cow<'_, Self>, EngineError> {
        let Some(target) = target else {
            return Ok(std::borrow::Cow::Borrowed(self));
        };
        Ok(match self.flavor.with_target(target)? {
            Some(flavor) => {
                let mut factory = self.clone();
                factory.flavor = flavor;
                std::borrow::Cow::Owned(factory)
            }
            None => std::borrow::Cow::Borrowed(self),
        })
    }
}

impl std::fmt::Debug for AcpEngineFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcpEngineFactory")
            .field("driver", &self.flavor.driver())
            .finish_non_exhaustive()
    }
}

enum Pending {
    Permission {
        responder: ValueResponder,
        options: Vec<Value>,
        /// The tool this approval showed, with the session its call belongs to (P2-B). Re-checked
        /// against the driver's record before an accept is sent.
        identity: Option<PermissionIdentity>,
        /// Suppress `allow_always` / session-wide approval caching for GOAT screen tools,
        /// Code Mode runners, and generic GOAT dispatchers (`goat_call`).
        suppress_session: bool,
        /// The turn of an `execute` approval: accepting it opens client terminals (v1
        /// adapter.ts:5261-5269).
        execute_turn: Option<String>,
    },
    Elicitation {
        responder: ValueResponder,
        form: Option<QuestionForm>,
        /// Legacy `session/elicitation` methods answer with the response nested in `action`.
        nested: bool,
    },
    /// A flavor's extension request waiting for the person (see [ExtRequest::AskUser]).
    ExtQuestion {
        responder: ValueResponder,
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

impl ExecuteGrants {
    fn allows(&self, turn: Option<&str>) -> bool {
        self.session || (turn.is_some() && self.turn.as_deref() == turn)
    }
}

fn respond_terminal(
    responder: ValueResponder,
    result: Result<Value, crate::client_terminals::TerminalError>,
) {
    let _ = match result {
        Ok(value) => responder.respond(value),
        Err((code, message)) => {
            responder.respond_with_error(agent_client_protocol::Error::new(code, message))
        }
    };
}

struct PermissionIdentity {
    /// The session the call belongs to (a subagent's for its own calls).
    session: String,
    identity: crate::approval_identity::ToolIdentity,
    /// The driver's record held the call when the approval was raised.
    recorded: bool,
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

struct ActiveTurn {
    turn_id: String,
    continuation: bool,
    projector: TurnProjector,
    /// The latest prompt of this turn; an earlier prompt's answer no longer settles it.
    prompt_seq: u64,
    interrupted: bool,
    settled_tx: watch::Sender<bool>,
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
    /// The finished prompt was held open only for native background commands (a flavor that does
    /// not defer for subagents, GOAT 1 #3822): running subagents do not hold it further.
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
    /// Local task waiting on `session/prompt`; aborted immediately on hard cancel/finalize.
    prompt_abort: Option<tokio::task::AbortHandle>,
    /// Input ids accepted via `steer()` on this turn; settled with `SteerUpdated` once the
    /// steered `session/prompt` completes or before `TurnFinished` on interrupt/failure.
    steered_inputs: Vec<InputId>,
    /// Most recent refused/denied/declined tool permission on the current prompt.
    permission_decline: Option<PermissionDeclineState>,
}

impl Drop for ActiveTurn {
    fn drop(&mut self) {
        if let Some(timer) = self.idle_timer.take() {
            timer.abort();
        }
        if let Some(timer) = self.transcript_timer.take() {
            timer.abort();
        }
    }
}

impl ActiveTurn {
    /// Reset prompt-echo tracking for a newly sent prompt (initial turn or steer).
    fn set_outgoing_prompt(&mut self, outgoing_prompt: Option<Vec<Value>>) {
        self.outgoing_prompt = outgoing_prompt;
        self.consumed_prompt_message_id = None;
        self.consumed_prompt_without_id = false;
    }

    fn record_permission_decline(&mut self, refusal_reason: Option<String>) {
        self.permission_decline = Some(PermissionDeclineState {
            assistant_seq_at_decline: self.projector.assistant_text_seq(),
            refusal_reason,
        });
    }

    fn permission_decline_without_reply(&self) -> Option<&PermissionDeclineState> {
        self.permission_decline.as_ref().filter(|decline| {
            self.projector.assistant_text_seq() <= decline.assistant_seq_at_decline
        })
    }

    fn resolve_done_outcome(&self) -> (TurnOutcome, TurnItemStatus) {
        match self.permission_decline_without_reply() {
            Some(PermissionDeclineState {
                refusal_reason: Some(reason),
                ..
            }) => (
                TurnOutcome::Failed {
                    reason: format!(
                        "Turn ended after tool permission was refused without a final response: {reason}."
                    ),
                },
                TurnItemStatus::Failed,
            ),
            Some(PermissionDeclineState {
                refusal_reason: None,
                ..
            }) => (TurnOutcome::Interrupted, TurnItemStatus::Interrupted),
            None => (TurnOutcome::Done, TurnItemStatus::Completed),
        }
    }

    /// v1 adapter.ts:3911-3929: on negotiated ACP v2, correlate one echoed user prompt by content
    /// and drop its `user_message` / `user_message_chunk` updates so they never feed
    /// injected-user-text handlers.
    fn consumes_echoed_prompt(&mut self, kind: &str, update: &Value) -> bool {
        let Some(outgoing) = self.outgoing_prompt.as_deref() else {
            return false;
        };
        if !matches!(kind, "user_message" | "user_message_chunk") {
            return false;
        }
        let message_id = str_field(update, "messageId").filter(|id| !id.is_empty());
        if let Some(consumed) = self.consumed_prompt_message_id.as_deref() {
            return message_id == Some(consumed);
        }
        if self.consumed_prompt_without_id {
            return false;
        }
        let matches_prompt = match kind {
            "user_message" => update
                .get("content")
                .and_then(Value::as_array)
                .is_some_and(|content| content.as_slice() == outgoing),
            "user_message_chunk" => {
                outgoing.len() == 1 && update.get("content") == Some(&outgoing[0])
            }
            _ => false,
        };
        if matches_prompt {
            if let Some(id) = message_id {
                self.consumed_prompt_message_id = Some(id.to_owned());
            } else {
                self.consumed_prompt_without_id = true;
            }
            return true;
        }
        false
    }
}

fn outgoing_v2_prompt(
    init: Option<&InitializeInfo>,
    blocks: &[ContentBlock],
) -> Option<Vec<Value>> {
    if init.is_none_or(|i| i.protocol_version != 2) {
        return None;
    }
    blocks
        .iter()
        .map(serde_json::to_value)
        .collect::<Result<Vec<_>, _>>()
        .ok()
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
    modes: Option<ModeState>,
    config_options: Vec<Value>,
    setup: SessionSetup,
    /// Text that goes in front of the next prompt (preamble, instructions without a system channel).
    preamble: Option<String>,
    runtime_mode: Option<goat2_contracts::RuntimeMode>,
    /// GOAT's last full-access mode write: (the mode the session was in before, the mode written).
    /// Leaving full access while the session is still in the written mode takes it back
    /// ([ModeContext::before_full_access]).
    full_access_write: Option<(String, String)>,
    /// The whole selection last written (model options such as reasoning effort included); any
    /// change (model or options) is written again.
    model_selection: Option<ModelSelection>,
    /// The latest `available_commands_update` list (probes read it; v1 probe.ts:470-476).
    available_commands: Option<Vec<Value>>,
    /// Agent-native subagents (see [crate::subagents]).
    subagents: SubagentTracker,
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
}

struct HeldWake {
    key: String,
    buffer: crate::wake::WakeBuffer,
    offered: bool,
    last_generic_frame: Option<std::time::Instant>,
    new_generic_cycle: bool,
    generic_replacements: u8,
}

// A slow response can pause for seconds between chunks; require a longer silence before
// treating subsequent registry output as another wake. Explicit provider wakes have their own ID.
const GENERIC_WAKE_QUIET: Duration = Duration::from_secs(30);
const MAX_GENERIC_WAKE_REPLACEMENTS: u8 = 2;

impl HeldWake {
    fn note_generic_frame(&mut self, now: std::time::Instant, quiet: Duration) {
        if self
            .last_generic_frame
            .is_some_and(|last| now.duration_since(last) >= quiet)
        {
            self.new_generic_cycle = true;
        }
        self.last_generic_frame = Some(now);
    }
}

fn monotonic_opt_u64(prev: Option<u64>, curr: Option<u64>) -> Option<u64> {
    match (prev, curr) {
        (Some(p), Some(c)) => Some(p.max(c)),
        (Some(p), None) => Some(p),
        (None, Some(c)) => Some(c),
        (None, None) => None,
    }
}

/// Enforce a monotonic non-decreasing floor for cumulative token usage fields across turns in the
/// same session while keeping `used_tokens` (the live context-fill gauge, which can drop after a
/// compaction) and `last_*` fields at the latest step's actual values.
fn merge_monotonic_token_usage(
    prev: Option<&ThreadTokenUsageSnapshot>,
    mut curr: ThreadTokenUsageSnapshot,
) -> ThreadTokenUsageSnapshot {
    if let Some(prev) = prev {
        curr.total_processed_tokens =
            monotonic_opt_u64(prev.total_processed_tokens, curr.total_processed_tokens);
        curr.input_tokens = monotonic_opt_u64(prev.input_tokens, curr.input_tokens);
        curr.cached_input_tokens =
            monotonic_opt_u64(prev.cached_input_tokens, curr.cached_input_tokens);
        curr.output_tokens = monotonic_opt_u64(prev.output_tokens, curr.output_tokens);
        curr.reasoning_output_tokens =
            monotonic_opt_u64(prev.reasoning_output_tokens, curr.reasoning_output_tokens);
    }
    curr
}

impl State {
    /// Emit `EngineEvent::TokenUsage` at most once for the active turn, clamping cumulative
    /// counters against `self.last_token_usage` so tail truncation can never make totals regress.
    fn emit_turn_token_usage(
        &mut self,
        turn_id: &str,
        override_usage: Option<ThreadTokenUsageSnapshot>,
        out: &mut Vec<EngineEvent>,
    ) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        if turn.token_usage_emitted {
            return;
        }
        let Some(usage) = override_usage.or_else(|| turn.pending_token_usage.take()) else {
            return;
        };
        turn.token_usage_emitted = true;
        let mut usage = merge_monotonic_token_usage(self.last_token_usage.as_ref(), usage);
        crate::context_limits::apply(
            &mut usage,
            self.context_size,
            self.model_selection.as_ref().map(|s| s.model.as_str()),
        );
        self.last_token_usage = Some(usage.clone());
        out.push(EngineEvent::TokenUsage {
            turn_id: Some(turn_id.to_owned()),
            usage,
        });
    }
}

struct Shared {
    flavor: Arc<dyn AcpFlavor>,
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
    /// `RuntimePolicy.extra_roots` write confinement.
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
    cwd: String,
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
}

impl Drop for Shared {
    fn drop(&mut self) {
        abort_url_auth_waits(&self.url_auth_waits);
    }
}

fn abort_url_auth_waits(waits: &Mutex<Vec<tokio::task::AbortHandle>>) {
    for wait in std::mem::take(&mut *waits.lock().unwrap_or_else(|e| e.into_inner())) {
        wait.abort();
    }
}

/// v1 probe.ts:466-481: a URL elicitation as the person sees it (a usable web URL, a bounded id
/// and message, v1 probeHelpers.ts:9-16); None is declined.
fn probe_url_auth_action(
    params: &Value,
    message: &str,
) -> Option<crate::registry::contracts::AcpRegistryUrlAuthAction> {
    use crate::probe::support::{bounded_opaque_value, bounded_text};
    let url = crate::probe::registry::normalize_web_url(params.get("url")?.as_str()?)?;
    let elicitation_id = bounded_opaque_value(params.get("elicitationId")?.as_str()?, 128)?;
    Some(crate::registry::contracts::AcpRegistryUrlAuthAction {
        elicitation_id,
        url,
        message: bounded_text(message, 1_024),
        created_at: None,
        expires_at: None,
    })
}

fn emit(shared: &Shared, event: EngineEvent) {
    let _ = shared.events.send(event);
}

fn provider_catalog_event(
    instance_id: &goat2_contracts::ProviderInstanceId,
    session_id: &str,
    config_epoch: u64,
    commands: &[Value],
) -> EngineEvent {
    let (slash_commands, skills) =
        crate::probe::registry::normalize_registry_commands(commands).to_wire();
    EngineEvent::ProviderCatalog {
        instance_id: instance_id.clone(),
        session_id: session_id.to_owned(),
        config_epoch,
        slash_commands,
        skills,
    }
}

fn json_or_null<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn meta_of(map: Option<Map<String, Value>>) -> Option<agent_client_protocol::v1::schema::Meta> {
    map.and_then(|m| serde_json::from_value(Value::Object(m)).ok())
}

/// v1 `hasAcpDeferredBackgroundWork` (deferredBackground.ts:13-43): background tasks the turn
/// waits for, subagents it started that still run, or native background commands that have not
/// reported yet (GOAT 1 #3822).
/// A native background command the turn can still be told has ended (one with a named task).
fn awaits_background_command_report(turn: &ActiveTurn) -> bool {
    turn.background_command_tasks
        .iter()
        .any(|task| !turn.unnamed_background_command_tasks.contains(task))
}

fn deferred_work(state: &State, turn: &ActiveTurn) -> bool {
    turn.projector.has_deferred_background_work()
        || awaits_background_command_report(turn)
        || (!turn.background_only_deferral && state.subagents.blocks_turn(&turn.turn_id))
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

fn format_silence_window(delay: Duration) -> String {
    if delay.as_secs() >= 60 && delay.as_secs().is_multiple_of(60) {
        let mins = delay.as_secs() / 60;
        if mins == 1 {
            "1 minute".to_owned()
        } else {
            format!("{mins} minutes")
        }
    } else if delay.as_secs() >= 1 && delay.subsec_millis() == 0 {
        let secs = delay.as_secs();
        if secs == 1 {
            "1 second".to_owned()
        } else {
            format!("{secs} seconds")
        }
    } else {
        format!("{} ms", delay.as_millis())
    }
}

fn silence_timeout_message(driver: &str, delay: Duration) -> String {
    let label = if driver == "antigravity" {
        "Antigravity"
    } else {
        driver
    };
    let window = format_silence_window(delay);
    format!(
        "{label} sent nothing for {window}, so GOAT stopped the turn and restarted the agent. Send a message to continue."
    )
}

/// Quiet window before settling a turn whose `session/prompt` stays open, or `None` when the turn
/// is still waiting on foreground tools, subagents, deferred background work, or pending client
/// requests.
///
/// Tier 1 (`after_schedule`): when the turn invoked a non-failed native turn-holding `schedule`
/// call (which `agy` leaves `in_progress` until the timer fires, with or without trailing text),
/// settle as `Done` after the short schedule window once no other foreground tools, open
/// reasoning, unfinished markdown, or non-daemon background commands remain.
///
/// Tier 2 (`after_silence`): when no foreground tools, subagents, deferred background work, or
/// pending requests are open, bound silence (including lingering non-daemon background commands)
/// by `after_silence` (15 minutes for Antigravity, matching GOAT 1 `AntigravityAdapterV2.ts:319`)
/// and fail the turn with an explicit warning notice rather than silently claiming `Done`.
fn idle_settlement_plan(
    policy: Option<IdleTurnSettlement>,
    state: &State,
    turn: &ActiveTurn,
) -> Option<IdlePlan> {
    let policy = policy?;
    if turn.interrupted
        || turn.prompt_settled.is_some()
        || !state.pending.is_empty()
        || state.subagents.blocks_turn(&turn.turn_id)
        || turn.projector.has_deferred_background_work()
        || turn
            .projector
            .has_running_tools_except(&turn.schedule_tool_calls)
    {
        return None;
    }
    if turn.schedule_settle_ready
        && !turn.schedule_tool_calls.is_empty()
        && !turn.projector.has_unfinished_markdown()
        && !turn.projector.has_open_reasoning()
        && turn.background_command_tasks.is_empty()
    {
        return Some(IdlePlan {
            delay: policy.after_schedule,
            outcome: IdleOutcome::Done,
        });
    }
    Some(IdlePlan {
        delay: policy.after_silence,
        outcome: IdleOutcome::SilenceTimeout(policy.after_silence),
    })
}

/// Returns the fast-`DONE` transcript settlement policy when the active turn is completely clear
/// of in-flight foreground tools, active native `schedule` calls, pending client requests,
/// blocking subagents, deferred background work, tracked background command tasks, open
/// reasoning, and unfinished markdown.
fn can_fast_settle_from_transcript(
    policy: Option<TranscriptSettlementPolicy>,
    state: &State,
    turn: &ActiveTurn,
) -> Option<TranscriptSettlementPolicy> {
    let policy = policy?;
    let _ = turn.transcript_baseline?;
    if !turn.transcript_settle_armed
        || turn.interrupted
        || turn.prompt_settled.is_some()
        || !state.pending.is_empty()
        || state.subagents.blocks_turn(&turn.turn_id)
        || turn.projector.has_deferred_background_work()
        || !turn.schedule_tool_calls.is_empty()
        || !turn.background_command_tasks.is_empty()
        || turn
            .projector
            .has_running_tools_except(&turn.schedule_tool_calls)
        || turn.projector.has_open_reasoning()
        || turn.projector.has_unfinished_markdown()
    {
        return None;
    }
    Some(policy)
}

fn mode_key_is_plan(text: &str) -> bool {
    let key: String = text
        .rsplit(['#', '/'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    key.contains("plan")
}

fn is_plan_session_mode(modes: Option<&ModeState>, config_options: &[Value]) -> bool {
    let (choices, current) = crate::registry::modes::mode_choices(modes, config_options);
    let Some(current_id) = current.as_deref() else {
        return false;
    };
    if mode_key_is_plan(current_id) {
        return true;
    }
    choices
        .iter()
        .find(|(id, _)| id == current_id)
        .is_some_and(|(_, name)| mode_key_is_plan(name))
}

impl Shared {
    fn conn(&self) -> Result<&Conn, EngineError> {
        self.conn
            .get()
            .ok_or_else(|| EngineError::Transport("ACP connection is not open".into()))
    }

    fn session_id(&self) -> String {
        self.session_id.get().cloned().unwrap_or_default()
    }

    /// Send a request and wait for its JSON answer.
    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, agent_client_protocol::Error> {
        let conn = self
            .conn
            .get()
            .ok_or_else(agent_client_protocol::Error::internal_error)?;
        let message = UntypedMessage::new(method, params)?;
        match tokio::time::timeout(timeout, conn.send_request(message).block_task()).await {
            Ok(result) => result,
            Err(_) => Err(agent_client_protocol::Error::new(
                agent_client_protocol::ErrorCode::INTERNAL_ERROR,
                format!("{method} timed out after {} s", timeout.as_secs()),
            )),
        }
    }

    /// [Self::request] whose write carries GOAT memory: with a gate, the request is written only
    /// under a permit of it (see [crate::send_gate]). The deadline covers the gate wait too; a
    /// request still waiting at its deadline is never written. A refusal writes nothing, marks the
    /// session refused ([Self::send_refused]) and is an error here (never retried).
    async fn request_gated(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        gate: Option<&Arc<dyn SendGate>>,
    ) -> Result<Value, agent_client_protocol::Error> {
        let Some(gate) = gate else {
            return self.request(method, params, timeout).await;
        };
        let conn = self
            .conn
            .get()
            .ok_or_else(agent_client_protocol::Error::internal_error)?;
        let prepared = conn.prepare_request(UntypedMessage::new(method, params)?);
        let id = serde_json::to_string(prepared.raw_id()).unwrap_or_default();
        let verdict = self.gated.register(id.clone(), Arc::clone(gate));
        let response = prepared.block_task();
        let refusal = || {
            self.send_refused.store(true, Ordering::SeqCst);
            agent_client_protocol::Error::new(
                agent_client_protocol::ErrorCode::INTERNAL_ERROR,
                format!("{method}: {SEND_REFUSED_MEMORY_WITHDRAWN}"),
            )
        };
        let answer = async {
            tokio::pin!(response);
            tokio::pin!(verdict);
            tokio::select! {
                biased;
                sent = &mut verdict => match sent {
                    Ok(crate::send_gate::Sent::Written) => response.await,
                    Ok(crate::send_gate::Sent::Refused) => Err(refusal()),
                    Ok(crate::send_gate::Sent::WriteFailed) | Err(_) => Err(
                        agent_client_protocol::Error::new(
                            agent_client_protocol::ErrorCode::INTERNAL_ERROR,
                            format!("{method} was not sent: the ACP connection closed"),
                        ),
                    ),
                },
                // Answered (so written), or failed before the writer's verdict (the connection
                // closed or it was never published): then it is dropped unwritten.
                answer = &mut response => {
                    if answer.is_err() {
                        self.gated.forget(&id);
                        if verdict.try_recv() == Ok(crate::send_gate::Sent::Refused) {
                            return Err(refusal());
                        }
                    }
                    answer
                }
            }
        };
        match tokio::time::timeout(timeout, answer).await {
            Ok(result) => result,
            Err(_) => Err(agent_client_protocol::Error::new(
                agent_client_protocol::ErrorCode::INTERNAL_ERROR,
                format!("{method} timed out after {} s", timeout.as_secs()),
            )),
        }
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), EngineError> {
        let message = UntypedMessage::new(method, params)
            .map_err(|e| EngineError::Transport(e.to_string()))?;
        self.conn()?
            .send_notification(message)
            .map_err(|e| EngineError::Transport(e.to_string()))
    }

    // ---- inbound -------------------------------------------------------------------------

    fn on_notification(self: &Arc<Self>, method: &str, params: Value) {
        if let ("mcp/message", Some(bridge)) = (method, self.mcp_over_acp.get().cloned()) {
            tokio::spawn(async move {
                let _ = bridge.notify(&params).await;
            });
            return;
        }
        match method {
            "session/update" => {
                let params = normalize_v1_session_update(params);
                // P0 replay suppression: unconditionally drop explicit replay notifications
                // (`_meta.isReplay`, `update._meta.isReplay`, `update.isReplay`) even mid-turn,
                // and drop all non-metadata updates during `session/load` / startup / before the
                // first live `session/prompt` turn starts so historical replay chunks can NEVER
                // leak into live turns, `call_records`, `unread_tool_calls`, or `subagents`.
                let pre_turn = self.loading_session.load(Ordering::SeqCst)
                    || self.session_id.get().is_none()
                    || !self.any_turn_started.load(Ordering::SeqCst);
                if should_drop_session_update(&params, pre_turn) {
                    return;
                }
                // Record what the agent sent before the flavor can relabel it (P2-B).
                if let (Some(session), Some(update)) =
                    (text_field(&params, "sessionId"), params.get("update"))
                {
                    let flavor = Arc::clone(&self.flavor);
                    self.state.lock().expect("state").call_records.observe(
                        &session,
                        update,
                        |tool| flavor.normalize_tool_call(tool),
                    );
                }
                let params = self.flavor.normalize_update(params);
                let active_update = self.on_session_update(&params);
                self.rearm_deferred_finalize();
                if active_update {
                    self.rearm_idle_settlement();
                    self.rearm_transcript_settlement();
                }
            }
            "elicitation/complete" | "session/elicitation/complete" => {
                if let Some(id) = text_field(&params, "elicitationId") {
                    let key = format!("elicitation:{id}");
                    if self
                        .state
                        .lock()
                        .expect("state")
                        .pending
                        .remove(&key)
                        .is_some()
                    {
                        emit(self, EngineEvent::RequestClosed { key });
                        self.rearm_idle_settlement();
                        self.rearm_transcript_settlement();
                    }
                }
            }
            _ => {
                let events = self.flavor.ext_notification(method, &params);
                let had_events = !events.is_empty();
                for event in events {
                    self.on_flavor_event(event);
                }
                self.rearm_deferred_finalize();
                if had_events {
                    self.rearm_idle_settlement();
                    self.rearm_transcript_settlement();
                }
            }
        }
    }

    fn on_flavor_event(self: &Arc<Self>, event: FlavorEvent) {
        match event {
            FlavorEvent::SessionUpdate(params) => {
                let _ = self.on_session_update(&params);
            }
            FlavorEvent::Notice { message, warning } => {
                let mut out = Vec::new();
                {
                    let mut state = self.state.lock().expect("state");
                    if let Some(turn) = state.turn.as_mut() {
                        turn.projector.notice(message, warning, &mut out);
                    }
                }
                for event in out {
                    emit(self, event);
                }
            }
            FlavorEvent::AuthUrl(url) => self.auth_required(Some(url), None),
            FlavorEvent::PromptComplete {
                session_id,
                prompt_id,
                stop_reason,
            } => {
                // v1 xaiAcpExtension.ts:1381-1390: only a pending prompt of this session settles
                // (round 7 part 4.2). One session has at most one prompt pending here, which is
                // v1's "exactly one pending" rule for a notification without a prompt id.
                if self.session_id.get() != Some(&session_id) {
                    return;
                }
                let current = self
                    .state
                    .lock()
                    .expect("state")
                    .turn
                    .as_ref()
                    .map(|t| (t.turn_id.clone(), t.prompt_seq));
                if let Some((turn_id, seq)) = current
                    && prompt_id.is_none_or(|id| id == prompt_id_of(&turn_id, seq))
                {
                    self.settle(&turn_id, seq, Ok(json!({ "stopReason": stop_reason })));
                }
            }
            FlavorEvent::PromptFailed {
                session_id,
                prompt_id,
                message,
            } => {
                if self.session_id.get() != Some(&session_id) {
                    return;
                }
                let current = self
                    .state
                    .lock()
                    .expect("state")
                    .turn
                    .as_ref()
                    .map(|t| (t.turn_id.clone(), t.prompt_seq));
                if let Some((turn_id, seq)) = current
                    && prompt_id.is_none_or(|id| id == prompt_id_of(&turn_id, seq))
                {
                    self.settle(&turn_id, seq, Err(message));
                }
            }
            FlavorEvent::FinishSubagent {
                session_id,
                child_session_id,
                status,
                result,
            } => {
                // v1 adapter.ts:5431-5439: only for the session this runtime serves.
                if self.session_id.get() != Some(&session_id) {
                    return;
                }
                let mut out = Vec::new();
                {
                    let mut guard = self.state.lock().expect("state");
                    let state = &mut *guard;
                    let mut turn = state.turn.as_mut().map(|t| TurnRef {
                        turn_id: &t.turn_id,
                        projector: &mut t.projector,
                    });
                    state.subagents.finish(
                        self.flavor.as_ref(),
                        &child_session_id,
                        status,
                        result,
                        &mut turn,
                        &mut out,
                    );
                }
                for event in out {
                    emit(self, event);
                }
            }
            FlavorEvent::BackgroundTask {
                session_id,
                task_id,
                status,
                output,
            } => {
                if self.session_id.get() != Some(&session_id) {
                    return;
                }
                let mut out = Vec::new();
                if let Some(turn) = self.state.lock().expect("state").turn.as_mut() {
                    turn.projector
                        .background_task(&task_id, status, output.as_deref(), &mut out);
                }
                for event in out {
                    emit(self, event);
                }
            }
            FlavorEvent::ForegroundWork {
                session_id,
                running,
            } => {
                // v1 adapter.ts:5440-5478: idle after running during the turn completes it.
                if self.session_id.get() != Some(&session_id) {
                    return;
                }
                let settle = {
                    let mut state = self.state.lock().expect("state");
                    match state.turn.as_mut() {
                        Some(turn) if !turn.interrupted => {
                            if running {
                                turn.work_accepted = true;
                                None
                            } else if turn.work_accepted {
                                Some((turn.turn_id.clone(), turn.prompt_seq))
                            } else {
                                None
                            }
                        }
                        _ => None,
                    }
                };
                if let Some((turn_id, seq)) = settle {
                    self.settle(&turn_id, seq, Ok(json!({ "stopReason": "end_turn" })));
                }
            }
        }
    }

    fn auth_required(&self, url: Option<String>, message: Option<String>) {
        if self.probe || self.suppress_instance_notifications {
            self.flavor.sign_in_required();
        } else {
            self.flavor
                .sign_in_required_for_instance(&self.provider_instance_key);
        }
        let turn_id = self
            .state
            .lock()
            .expect("state")
            .turn
            .as_ref()
            .map(|t| t.turn_id.clone());
        let message =
            message.unwrap_or_else(|| format!("Sign in to {} to continue.", self.flavor.driver()));
        emit(
            self,
            EngineEvent::AuthRequired {
                turn_id,
                url,
                message,
                key: None,
            },
        );
    }

    /// v1 `followsAgentWorkState` (adapter.ts:499-502): only on negotiated ACP v2.
    fn native_children(&self) -> bool {
        self.flavor.follows_agent_work_state()
            && self.init.get().is_some_and(|i| i.protocol_version == 2)
    }

    fn on_session_update(self: &Arc<Self>, params: &Value) -> bool {
        let _gate = self.wake_gate.lock().expect("wake gate");
        self.on_session_update_inner(params, false)
    }

    fn on_session_update_inner(self: &Arc<Self>, params: &Value, replay: bool) -> bool {
        // v1 makeUndecodableNotificationHandler (autoAcceptEdits.ts:133-155): what an unreadable
        // update may have changed stays unknown to auto-accept (final review finding 2).
        if let Some((session, tool_call)) = unread_tool_call_update(params) {
            self.state
                .lock()
                .expect("state")
                .unread_tool_calls
                .add(session.as_deref(), tool_call.as_deref());
        }
        // v1 adapter.ts:4873-4879: a tool call's embedded terminal shows that terminal's output.
        let resolved = self.terminals.as_ref().and_then(|terminals| {
            crate::client_terminals::resolve_embedded_terminals(params, terminals)
        });
        let params = resolved.as_ref().unwrap_or(params);
        let Some(update) = params.get("update") else {
            return false;
        };
        // Updates of other sessions are the agent's subagents (v1 adapter.ts:3817-3879). Some
        // runtimes (e.g. `agy_acp_server 1.5.20`) emit child tool updates on the root `sessionId`
        // with `<childUuid>:<callId>` as `toolCallId`; route those through `child_update` too.
        let session = text_field(params, "sessionId");
        let child = session
            .as_deref()
            .filter(|s| self.session_id.get().is_some_and(|own| own != s))
            .map(str::to_owned)
            .or_else(|| {
                let own = self.session_id.get().map(String::as_str)?;
                if session.as_deref() != Some(own) {
                    return None;
                }
                self.flavor
                    .subagent_tool_session(update)
                    .filter(|child_session| !child_session.eq_ignore_ascii_case(own))
            });
        // v1 adapter.ts:3880-3899: the wake belongs to a new provider turn.
        let (continuation, held, idle, quarantined, finish) = {
            let state = self.state.lock().expect("state");
            let finish = match state.turn.as_ref() {
                Some(_) if state.wake.as_ref().is_some_and(|wake| wake.offered) => None,
                Some(turn) if turn.prompt_settled.is_some() => Some((
                    turn.turn_id.clone(),
                    turn.prompt_seq,
                    (!deferred_work(&state, turn))
                        .then(|| turn.prompt_settled.clone())
                        .flatten(),
                )),
                _ => None,
            };
            (
                state.turn.as_ref().is_some_and(|turn| turn.continuation),
                state.wake.is_some(),
                state.turn.is_none(),
                state.stopped_wake_quarantine,
                finish,
            )
        };
        let is_wake = self.flavor.is_wake_notification(params);
        let generic_wake = idle
            && self
                .init
                .get()
                .is_some_and(|init| self.flavor.enables_post_settle_continuation(init));
        if !replay
            && is_wake
            && quarantined
            && child.is_none()
            && session.as_deref() == self.session_id.get().map(String::as_str)
        {
            return false;
        }
        if !replay
            && !continuation
            && child.is_none()
            && (is_wake || held && idle || generic_wake)
            && session.as_deref() == self.session_id.get().map(String::as_str)
        {
            if let Some((turn_id, seq, Some(result))) = finish {
                self.finalize(&turn_id, seq, result);
            }
            let mut state = self.state.lock().expect("state");
            if state.stopped_wake_quarantine {
                return false;
            }
            let background_running = state
                .turn
                .as_ref()
                .is_some_and(|turn| turn.prompt_settled.is_some() && deferred_work(&state, turn));
            if state.turn.is_none() || held && is_wake || background_running {
                if generic_wake
                    && !is_wake
                    && let Some(wake) = state.wake.as_mut()
                {
                    wake.note_generic_frame(std::time::Instant::now(), GENERIC_WAKE_QUIET);
                }
                let (evidence, result) = crate::wake::evidence(params, self.flavor.as_ref());
                if !evidence || !crate::wake::should_buffer(params, background_running) {
                    return false;
                }
                if state.wake.is_none() {
                    let key = format!("wake:{}", uuid::Uuid::new_v4());
                    state.wake = Some(HeldWake {
                        key,
                        buffer: Default::default(),
                        offered: false,
                        last_generic_frame: None,
                        new_generic_cycle: false,
                        generic_replacements: 0,
                    });
                }
                let wake = state.wake.as_mut().expect("wake");
                if generic_wake && !is_wake && wake.last_generic_frame.is_none() {
                    wake.note_generic_frame(std::time::Instant::now(), GENERIC_WAKE_QUIET);
                }
                // v1 adapter.ts:3071-3081 keeps one offer. GOAT 2's host can drop a queued
                // offer without notifying us, so a new wake replaces it with a fresh key.
                let admitted = wake.buffer.append(params.clone(), result);
                if result
                    && !background_running
                    && ((!wake.offered && admitted)
                        || (wake.offered
                            && (is_wake
                                || (wake.new_generic_cycle
                                    && wake.generic_replacements < MAX_GENERIC_WAKE_REPLACEMENTS))))
                {
                    if wake.offered {
                        wake.key = format!("wake:{}", uuid::Uuid::new_v4());
                        if !is_wake {
                            wake.generic_replacements += 1;
                        }
                    }
                    wake.offered = true;
                    wake.new_generic_cycle = false;
                    emit(
                        self,
                        EngineEvent::ContinuationRequested {
                            key: wake.key.clone(),
                            text: "The agent continued after background work finished.".into(),
                        },
                    );
                }
                return false;
            }
        }
        let native_children = self.native_children();
        let flavor = self.flavor.as_ref();
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let subagent_event = native_children
            .then(|| flavor.extract_subagent_session_event(params))
            .flatten();
        let mut counts_as_activity = true;
        let mut out = Vec::new();
        let mut updated_config_options: Option<Vec<Value>> = None;
        {
            let mut guard = self.state.lock().expect("state");
            let state = &mut *guard;
            // Invalidate a pending quiet timer while holding the same lock that projects the
            // frame; rearming after this method returns must not leave a race window.
            if let Some(turn) = state.turn.as_mut()
                && turn.prompt_settled.is_some()
            {
                turn.finalize_generation += 1;
                turn.last_deferred_update = std::time::Instant::now();
            }
            // v1 adapter.ts:3911-3929: drop a v2 agent's echoed prompt before user-message
            // handlers see it.
            if subagent_event.is_none()
                && child.is_none()
                && matches!(kind, "user_message" | "user_message_chunk")
                && state
                    .turn
                    .as_mut()
                    .is_some_and(|turn| turn.consumes_echoed_prompt(kind, update))
            {
                return false;
            }
            // ACP: after session/cancel the agent may still report what it was doing until it
            // answers the prompt; those updates belong to the turn.
            let mut updated_tool_id: Option<String> = None;
            let mut user_wake_text: Option<String> = None;
            let mut substantive_turn_output = false;
            {
                let mut turn = state.turn.as_mut().map(|t| TurnRef {
                    turn_id: &t.turn_id,
                    projector: &mut t.projector,
                });
                if let Some(event) = subagent_event {
                    state
                        .subagents
                        .session_event(flavor, event, &mut turn, &mut out);
                } else if let Some(child) = &child {
                    state.subagents.child_update(
                        flavor,
                        native_children,
                        child,
                        update,
                        &mut turn,
                        &mut out,
                    );
                } else {
                    match kind {
                        "current_mode_update" => {
                            counts_as_activity = false;
                            if let (Some(modes), Some(id)) =
                                (state.modes.as_mut(), text_field(update, "currentModeId"))
                            {
                                modes.current_mode_id = id;
                            }
                        }
                        "config_option_update" => {
                            counts_as_activity = false;
                            if let Some(options) =
                                update.get("configOptions").and_then(Value::as_array)
                            {
                                state.config_options = options.clone();
                                state.config_options_from_update = true;
                                updated_config_options = Some(options.clone());
                            }
                            self.advertised.send_modify(|n| *n += 1);
                        }
                        "available_commands_update" => {
                            counts_as_activity = false;
                            state.available_commands = Some(
                                update
                                    .get("availableCommands")
                                    .and_then(Value::as_array)
                                    .cloned()
                                    .unwrap_or_default(),
                            );
                            flavor.available_commands_updated(
                                &self.provider_instance_key,
                                state.available_commands.as_deref().unwrap_or_default(),
                            );
                            if let Some(session_id) = session.as_ref() {
                                out.push(provider_catalog_event(
                                    &self.provider_instance_id,
                                    session_id,
                                    self.provider_catalog_epoch,
                                    state.available_commands.as_deref().unwrap_or_default(),
                                ));
                            }
                            self.advertised.send_modify(|n| *n += 1);
                            // The turn still shows the commands (v1 projects them too).
                            if let Some(turn) = turn.as_mut() {
                                turn.projector.apply(update, &mut out);
                            }
                        }
                        "usage_update" | "session_info_update" => {
                            counts_as_activity = false;
                            if kind == "usage_update"
                                && let Some(size) = update
                                    .get("size")
                                    .and_then(Value::as_u64)
                                    .filter(|s| *s > 0)
                            {
                                state.context_size = Some(size);
                            }
                            if let Some(turn) = turn.as_mut() {
                                turn.projector.apply(update, &mut out);
                            }
                        }
                        "tool_call" | "tool_call_update" => {
                            let route = state.subagents.root_tool(
                                flavor,
                                native_children,
                                update,
                                &mut turn,
                                &mut out,
                            );
                            if let (ToolRoute::Project(update), Some(turn)) = (route, turn.as_mut())
                            {
                                updated_tool_id = text_field(&update, "toolCallId");
                                turn.projector.apply(&update, &mut out);
                                substantive_turn_output = true;
                            }
                        }
                        // v1 adapter.ts:4047-4111: injected user text carries background output (the
                        // projector's) and subagent ends (the tracker's, also after the turn).
                        "user_message_chunk" | "user_message" => {
                            if kind == "user_message_chunk"
                                && let Some(turn) = turn.as_mut()
                            {
                                turn.projector.apply(update, &mut out);
                            }
                            user_wake_text = user_message_text(update.get("content"));
                            if kind == "user_message_chunk"
                                && let Some(text) = user_wake_text.as_deref()
                            {
                                state
                                    .subagents
                                    .injected_user_text(flavor, text, &mut turn, &mut out);
                            }
                        }
                        "agent_message_chunk" | "agent_message" => {
                            substantive_turn_output = true;
                            if let Some(turn) = turn.as_mut() {
                                turn.projector.apply(update, &mut out);
                            }
                        }
                        _ => {
                            if let Some(turn) = turn.as_mut() {
                                turn.projector.apply(update, &mut out);
                            }
                        }
                    }
                }
            }
            if let Some(active) = state.turn.as_mut() {
                if substantive_turn_output {
                    active.transcript_settle_armed = true;
                    if !active.schedule_tool_calls.is_empty() {
                        active.schedule_settle_ready = true;
                    }
                }
                if let Some(text) = user_wake_text.as_deref() {
                    for (task_id, status) in flavor.ended_background_command_tasks(text) {
                        active.background_command_tasks.remove(&task_id);
                        // The command handed to this task ends with it (GOAT 1 #3822).
                        active
                            .projector
                            .background_task(&task_id, status, None, &mut out);
                    }
                }
                // Native background tasks this tool call ended (a report or a kill): their
                // commands end with them, so a run held open for them can finish (GOAT 1 #3822).
                let mut ended = Vec::new();
                if let Some(tool_id) = updated_tool_id
                    && let Some(tool) = active.projector.tool(&tool_id)
                {
                    if flavor.is_turn_holding_schedule_tool(tool) {
                        active.schedule_tool_calls.insert(tool.tool_call_id.clone());
                        active.schedule_settle_ready = true;
                    } else if tool.status.as_deref() == Some("failed") {
                        active.schedule_tool_calls.remove(&tool.tool_call_id);
                    }
                    if tool.is_terminal() {
                        if let Some(task_id) = flavor.background_command_task_id(tool) {
                            if task_id == tool.tool_call_id {
                                active
                                    .unnamed_background_command_tasks
                                    .insert(task_id.clone());
                            }
                            active.background_command_tasks.insert(task_id);
                        }
                        if let Some(task_id) = flavor.cleared_background_command_task_id(tool)
                            && active
                                .processed_task_kills
                                .insert(tool.tool_call_id.clone())
                        {
                            ended.push((task_id, BackgroundStatus::Completed));
                        }
                        ended.extend(
                            flavor
                                .background_task_completions(tool)
                                .into_iter()
                                .filter(|c| c.status != BackgroundStatus::Running)
                                .map(|c| (c.task_id, c.status)),
                        );
                    }
                }
                for (task_id, status) in ended {
                    active.background_command_tasks.remove(&task_id);
                    active
                        .projector
                        .background_task(&task_id, status, None, &mut out);
                }
            }
        }
        if let Some(options) = updated_config_options {
            if self.probe || self.suppress_instance_notifications {
                self.flavor.config_options_updated(&options);
            } else {
                self.flavor
                    .config_options_updated_for_instance(&self.provider_instance_key, &options);
            }
        }
        for event in out {
            emit(self, event);
        }
        counts_as_activity
    }

    fn on_request(self: &Arc<Self>, method: &str, params: Value, responder: ValueResponder) {
        // Any inbound agent-to-client request (MCP, fs/read, terminal, permission, elicitation,
        // extension) proves the agent is actively working or waiting on the client.
        if (self.idle_turn_settlement.is_some() || self.transcript_settlement.is_some())
            && let Some(turn) = self.state.lock().expect("state").turn.as_mut()
        {
            turn.idle_generation += 1;
            if let Some(timer) = turn.idle_timer.take() {
                timer.abort();
            }
            turn.transcript_generation += 1;
            if let Some(timer) = turn.transcript_timer.take() {
                timer.abort();
            }
        }
        if let ("mcp/connect" | "mcp/message" | "mcp/disconnect", Some(bridge)) =
            (method, self.mcp_over_acp.get().cloned())
        {
            let method = method.to_owned();
            let shared = Arc::clone(self);
            tokio::spawn(async move {
                let result = match method.as_str() {
                    "mcp/connect" => bridge.connect(&params),
                    "mcp/message" => bridge.message(&params).await,
                    _ => bridge.disconnect(&params).await,
                };
                let _ = match result {
                    Ok(value) => responder.respond(value),
                    Err(message) => {
                        responder.respond_with_error(agent_client_protocol::Error::new(
                            agent_client_protocol::ErrorCode::INTERNAL_ERROR,
                            message,
                        ))
                    }
                };
                shared.rearm_idle_settlement();
                shared.rearm_transcript_settlement();
            });
            return;
        }
        if self.text_generation {
            match method {
                "session/request_permission" => {
                    let _ = responder.respond(json!({ "outcome": { "outcome": "cancelled" } }));
                }
                "elicitation/create" => {
                    let _ = responder.respond(json!({ "action": "decline" }));
                }
                "session/elicitation" | "_session/elicitation" => {
                    let _ = responder.respond(json!({ "outcome": { "action": "decline" } }));
                }
                _ => {
                    let _ = responder.respond_with_error(agent_client_protocol::Error::new(
                        -32601,
                        "Tools and user input are disabled for text generation.",
                    ));
                }
            }
            return;
        }
        match method {
            "session/request_permission" => self.on_permission(params, responder),
            "elicitation/create" => self.on_elicitation(params, responder, false),
            "session/elicitation" | "_session/elicitation" => {
                self.on_elicitation(params, responder, true)
            }
            // v1 adapter.ts:5081-5087 + #48738: the flavor's client file reader, with the thread's
            // folder, added workspace folders (`policy.extra_roots`), this session's attachments,
            // and host-resolved read-only skill roots.
            "fs/read_text_file" => {
                let (cwd, extra_roots) = {
                    let policy = self.policy.lock().expect("policy");
                    (
                        policy.cwd.clone(),
                        policy
                            .extra_roots
                            .iter()
                            .filter(|r| !r.trim().is_empty())
                            .map(PathBuf::from)
                            .collect::<Vec<_>>(),
                    )
                };
                let attachments = self.attachment_files.lock().expect("attachments").clone();
                let readable_roots =
                    readable_roots_for_client_read(&attachments, &self.skill_read_roots);
                match self.flavor.read_text_file(
                    &params,
                    cwd.as_deref(),
                    &extra_roots,
                    &readable_roots,
                ) {
                    None => {
                        let _ = responder
                            .respond_with_error(agent_client_protocol::Error::method_not_found());
                    }
                    Some(read) => {
                        let _ = match read.response {
                            Ok(value) => responder.respond(value),
                            Err((code, message)) => responder.respond_with_error(
                                agent_client_protocol::Error::new(code, message),
                            ),
                        };
                        for event in read.events {
                            self.on_flavor_event(event);
                        }
                    }
                }
            }
            "terminal/create"
            | "terminal/output"
            | "terminal/wait_for_exit"
            | "terminal/kill"
            | "terminal/release"
                if self.terminals.is_some() =>
            {
                self.on_terminal_request(method, params, responder);
            }
            _ => match self.flavor.ext_request_action(method, &params) {
                ExtRequest::Respond(result) => {
                    let _ = responder.respond(result);
                }
                ExtRequest::Unhandled => {
                    let _ = responder
                        .respond_with_error(agent_client_protocol::Error::method_not_found());
                }
                ExtRequest::CapturePlan {
                    markdown,
                    fallback,
                    response,
                } => {
                    let mut out = Vec::new();
                    if let Some(turn) = self.state.lock().expect("state").turn.as_mut() {
                        // v1 `extractXAiExitPlanMarkdown(params, lastProposedPlanMarkdown)`.
                        let markdown = markdown
                            .or_else(|| turn.projector.last_proposed_plan())
                            .unwrap_or(fallback);
                        turn.projector.proposed_plan(markdown, &mut out);
                    }
                    for event in out {
                        emit(self, event);
                    }
                    let _ = responder.respond(response);
                }
                ExtRequest::AskUser {
                    native_id,
                    summary,
                    questions,
                    answer,
                } => self.on_ext_question(
                    native_id,
                    summary,
                    questions,
                    answer,
                    self.provider_native_request(&params),
                    responder,
                ),
            },
        }
        self.rearm_idle_settlement();
        self.rearm_transcript_settlement();
    }

    /// v1 `wireAcpRuntimeTerminalHandlers` (adapter.ts:4950-4961).
    fn on_terminal_request(&self, method: &str, params: Value, responder: ValueResponder) {
        let Some(terminals) = self.terminals.clone() else {
            return;
        };
        match method {
            "terminal/create" => {
                let result = self
                    .allow_client_execute()
                    .and_then(|()| terminals.create(&params));
                respond_terminal(responder, result);
            }
            "terminal/output" => respond_terminal(responder, terminals.output(&params)),
            "terminal/kill" => respond_terminal(responder, terminals.kill(&params)),
            "terminal/wait_for_exit" => {
                tokio::spawn(async move {
                    respond_terminal(responder, terminals.wait_for_exit(&params).await);
                });
            }
            _ => {
                tokio::spawn(async move {
                    respond_terminal(responder, terminals.release(&params).await);
                });
            }
        }
    }

    /// v1 `guardClientTerminalCreate` (adapter.ts:4916-4948): client terminals run with GOAT's
    /// privileges, so the thread's policy decides; under an asking policy an approved `execute`
    /// permission of this turn (or one accepted for the session) opens them.
    fn allow_client_execute(&self) -> Result<(), crate::client_terminals::TerminalError> {
        let policy = self.policy.lock().expect("policy").clone();
        let disposition = crate::policy::operation_disposition(
            &policy,
            Some("execute"),
            &crate::policy::ChangedPaths::Known(Vec::new()),
        );
        let turn = self
            .state
            .lock()
            .expect("state")
            .turn
            .as_ref()
            .map(|t| t.turn_id.clone());
        let granted = self
            .execute_grants
            .lock()
            .expect("grants")
            .allows(turn.as_deref());
        let message = match disposition {
            Disposition::Allow => return Ok(()),
            Disposition::Ask if granted => return Ok(()),
            Disposition::Ask => {
                "The active GOAT runtime policy requires approval for terminal/create. Request permission with session/request_permission before retrying."
            }
            Disposition::Deny => "The active GOAT runtime policy does not allow terminal/create.",
        };
        Err((-32603, message.to_owned()))
    }

    fn provider_native_request(&self, params: &Value) -> bool {
        let request_session = text_field(params, "sessionId").unwrap_or_default();
        let root_session = self.session_id.get().cloned().unwrap_or_default();
        request_session != root_session
    }

    fn on_permission(&self, params: Value, responder: ValueResponder) {
        let options: Vec<Value> = self.flavor.answerable_permission_options(
            params
                .get("options")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        );
        let mut answerable_params = params.clone();
        if let Some(object) = answerable_params.as_object_mut() {
            object.insert("options".into(), Value::Array(options.clone()));
        }
        let provider_native = self.provider_native_request(&answerable_params);
        // v1 adapter.ts:5128-5147: a question asked through the permission method.
        match self.flavor.permission_request_action(&answerable_params) {
            None => {}
            Some(ExtRequest::AskUser {
                native_id,
                summary,
                questions,
                answer,
            }) => {
                self.on_ext_question(
                    native_id,
                    summary,
                    questions,
                    answer,
                    provider_native,
                    responder,
                );
                return;
            }
            Some(ExtRequest::Respond(value)) => {
                let _ = responder.respond(value);
                return;
            }
            Some(ExtRequest::Unhandled | ExtRequest::CapturePlan { .. }) => {
                let _ = responder.respond(cancelled());
                return;
            }
        }
        let policy = self.policy.lock().expect("policy").clone();
        let tool_call = params.get("toolCall").cloned().unwrap_or(Value::Null);
        // P2-B: which tool this approval is for, from the request, the driver's raw record of the
        // call's updates and the tracked (normalized) call. Resolved before any policy can allow
        // it, so a contradiction is refused in every mode (crate::approval_identity).
        let call_session = text_field(&params, "sessionId")
            .or_else(|| self.session_id.get().cloned())
            .unwrap_or_default();
        // The projector tracks the root session's calls only; a subagent's call ids may repeat the
        // root's (both number their calls), so its tracked call is never read for a child.
        let root_session = self
            .session_id
            .get()
            .is_some_and(|own| *own == call_session);
        let resolution = {
            let state = self.state.lock().expect("state");
            let call_id = text_field(&tool_call, "toolCallId");
            let permission = approval_identity::claim_of_payload(&tool_call, |tool| {
                self.flavor.normalize_tool_call(tool)
            });
            let record = call_id
                .as_deref()
                .and_then(|id| state.call_records.view(&call_session, id));
            let tracked = match (&call_id, state.turn.as_ref()) {
                (Some(id), Some(turn)) if root_session => {
                    turn.projector.tool(id).map(approval_identity::claim_of)
                }
                _ => None,
            };
            let resolution = approval_identity::resolve(
                call_id.as_deref(),
                &permission,
                record.as_ref(),
                tracked.as_ref(),
            );
            (resolution, record.is_some())
        };
        let (resolution, recorded) = resolution;
        let identity = match resolution {
            Resolution::Refused(reason) => {
                self.refuse_permission(reason, &options, responder);
                return;
            }
            Resolution::Identified(identity) => Some(identity),
            Resolution::Ordinary => None,
        };
        // v1 adapter.ts:5148-5175 with autoAcceptPolicyRequest (autoAcceptEdits.ts:148-160): policy
        // reads every path this call's updates named, not only the request's (final review
        // finding 2). Tracked calls are the root session's.
        let (policy_request, session_in_plan_mode) = {
            let state = self.state.lock().expect("state");
            let session = text_field(&params, "sessionId");
            let own = session
                .as_deref()
                .is_none_or(|s| self.session_id.get().is_some_and(|own| own == s));
            let id = text_field(&tool_call, "toolCallId");
            let (kind, paths) = match (&id, state.turn.as_ref()) {
                (Some(id), Some(turn)) if own => turn.projector.tracked_call(id),
                _ => (None, None),
            };
            let unread = id.as_deref().is_some_and(|id| {
                state
                    .unread_tool_calls
                    .has(session.as_deref().unwrap_or_default(), id)
            });
            let plan = is_plan_session_mode(state.modes.as_ref(), &state.config_options);
            (
                auto_accept_policy_request(&params, kind.as_deref(), paths.as_ref(), unread),
                plan,
            )
        };
        let has_plan_bypass_option = options.iter().any(|opt| {
            opt.get("optionId")
                .and_then(Value::as_str)
                .is_some_and(mode_key_is_plan)
        });
        let is_unknown_mode = matches!(
            policy.runtime_mode,
            goat2_contracts::RuntimeMode::Unknown(_)
        );
        let in_plan_mode = session_in_plan_mode
            || has_plan_bypass_option
            || matches!(
                &policy.runtime_mode,
                goat2_contracts::RuntimeMode::Unknown(mode) if mode_key_is_plan(mode)
            );
        // Always evaluate flavor/policy disposition first so explicit `Deny` rules are never
        // bypassed. In non-plan known runtime modes, verified `goat_run` (sandboxed Code Mode
        // outer runner — individual gated calls inside the script enforce policy on the host) and
        // `goat_describe` (strictly read-only catalog lookup) are auto-allowed when policy does
        // not deny them. In plan mode, only read-only `goat_describe` may be auto-allowed;
        // `goat_run` must not bypass plan-mode restrictions.
        let policy_disposition = self.flavor.permission_disposition(&policy, &policy_request);
        let disposition = if policy_disposition == Disposition::Deny {
            Disposition::Deny
        } else if let Some(id) = identity.as_ref() {
            let allow_describe = id.is_describe() && !is_unknown_mode;
            let allow_code_run = id.is_code_run() && !in_plan_mode && !is_unknown_mode;
            if allow_describe || allow_code_run {
                Disposition::Allow
            } else if id.is_code_run() && in_plan_mode {
                Disposition::Ask
            } else {
                policy_disposition
            }
        } else {
            policy_disposition
        };
        match disposition {
            Disposition::Allow => {
                // v1 `selectAutoApprovedPermissionOption`: allow-once first, then the flavor's
                // session choice (never a broader grant listed before it, final review finding 1).
                // Outside full-access, never fall back to `allow_always` for non-cacheable GOAT
                // screen/runner/dispatcher tools so an auto-allowed call cannot persist a session
                // grant covering future `screen.run` calls.
                let block_session_fallback = policy.runtime_mode
                    != goat2_contracts::RuntimeMode::FullAccess
                    && identity
                        .as_ref()
                        .is_some_and(approval_identity::ToolIdentity::is_non_cacheable_goat);
                if let Some(option_id) = self
                    .flavor
                    .permission_option_id(&options, PermissionChoice::Accept)
                    .or_else(|| {
                        (!block_session_fallback).then(|| {
                            self.flavor
                                .permission_option_id(&options, PermissionChoice::AcceptForSession)
                        })?
                    })
                {
                    let _ = responder.respond(selected(&option_id));
                    return;
                }
            }
            Disposition::Deny => {
                if let Some(turn) = self.state.lock().expect("state").turn.as_mut() {
                    turn.record_permission_decline(Some(
                        "policy denied the tool permission".to_owned(),
                    ));
                }
                let _ = responder.respond(
                    self.flavor
                        .permission_option_id(&options, PermissionChoice::Decline)
                        .map(|id| selected(&id))
                        .unwrap_or_else(cancelled),
                );
                return;
            }
            Disposition::Ask => {}
        }
        let mut out = Vec::new();
        {
            let mut state = self.state.lock().expect("state");
            let Some(turn) = state.turn.as_mut() else {
                drop(state);
                let _ = responder.respond(cancelled());
                return;
            };
            // Permission tool calls do not pass through session-update normalization. Classify
            // their original input before a flavor can bound it or drop a proxy's routing path,
            // while never treating ordinary shell command `title` prose as screen identity.
            let signal = approval_identity::has_screen_or_cell_signal(
                tool_call.get("kind").and_then(Value::as_str),
                tool_call.get("name").and_then(Value::as_str),
                tool_call.get("title").and_then(Value::as_str),
                tool_call.get("rawInput"),
            ) || text_field(&tool_call, "toolCallId")
                .filter(|_| root_session)
                .and_then(|id| turn.projector.tool(&id))
                .is_some_and(|tracked| {
                    tracked.is_screen
                        || tracked.is_code_run
                        || approval_identity::has_screen_or_cell_signal(
                            tracked.kind.as_deref(),
                            tracked.name.as_deref(),
                            tracked.title.as_deref(),
                            tracked
                                .raw_input
                                .as_ref()
                                .or_else(|| tool_call.get("rawInput")),
                        )
                });
            // Only an identified GOAT screen or Code Mode tool passes a screen-redaction signal.
            // resolve() already refuses a signal without that identity; this keeps both checks
            // aligned.
            let screen = identity.as_ref().is_some_and(|i| i.is_screen());
            let code_run = identity.as_ref().is_some_and(|i| i.is_code_run());
            if signal && !(screen || code_run) {
                drop(state);
                self.refuse_permission(
                    "a screen call without a complete tool identity",
                    &options,
                    responder,
                );
                return;
            }
            let mut projected_call = tool_call.clone();
            if screen && let Some(call) = projected_call.as_object_mut() {
                let safe_title = tool_call
                    .get("rawInput")
                    .and_then(goat2_contracts::extract_safe_cell_title)
                    .and_then(|t| self.tool_redaction.scrub_safe_cell_title(Some(&t)));
                let mut raw = serde_json::Map::new();
                raw.insert("path".into(), serde_json::json!("screen.run"));
                if let Some(safe_title) = safe_title {
                    raw.insert("title".into(), Value::String(safe_title));
                }
                call.insert("title".into(), Value::String("Screen tool".into()));
                // Keep the identity recognizable after flavor normalization as well, so later
                // tool updates cannot project this request's source as an ordinary tool call.
                call.insert("name".into(), Value::String("goat_screen_run".into()));
                call.insert("rawInput".into(), Value::Object(raw));
            } else if code_run && let Some(call) = projected_call.as_object_mut() {
                let mut sanitized = goat2_contracts::sanitize_code_run_input(
                    tool_call.get("rawInput").unwrap_or(&Value::Null),
                );
                self.tool_redaction.scrub_target(&mut sanitized);
                let safe_title = sanitized
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                call.insert(
                    "title".into(),
                    Value::String(safe_title.unwrap_or_else(|| "Code mode".into())),
                );
                call.insert("name".into(), Value::String("goat_run".into()));
                call.insert("rawInput".into(), sanitized);
            }
            let tool = turn.projector.observe_tool_call(&projected_call);
            turn.projector.close_segments(&mut out);
            let turn_id = turn.turn_id.clone();
            let tool_item = tool
                .as_ref()
                .map(|t| turn.projector.tool_item_id(&t.tool_call_id));
            state.request_counter += 1;
            let key = format!("permission:{}", state.request_counter);
            let kind = tool.as_ref().and_then(|t| t.kind.clone());
            let request_kind = match kind.as_deref() {
                Some("execute") => ProviderRequestKind::Command,
                Some("edit" | "delete" | "move") => ProviderRequestKind::FileChange,
                Some("read") => ProviderRequestKind::FileRead,
                _ => ProviderRequestKind::Permission,
            };
            let title = if screen {
                "Screen tool".to_owned()
            } else if code_run {
                tool.as_ref()
                    .and_then(|t| {
                        self.tool_redaction
                            .scrub_safe_cell_title(t.cell_title.as_deref())
                    })
                    .unwrap_or_else(|| "Code mode".to_owned())
            } else if request_kind == ProviderRequestKind::Command && identity.is_some() {
                tool.as_ref()
                    .and_then(|t| {
                        crate::items::tool_command(t).or_else(|| {
                            t.raw_input
                                .as_ref()
                                .and_then(|i| i.get("CommandLine"))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned)
                        })
                    })
                    .or_else(|| tool.as_ref().and_then(|t| t.title.clone()))
                    .unwrap_or_else(|| "Permission requested".to_owned())
            } else {
                tool.as_ref()
                    .and_then(|t| t.title.clone())
                    .unwrap_or_else(|| "Permission requested".to_owned())
            };
            let suppress_session = signal
                || identity
                    .as_ref()
                    .is_some_and(approval_identity::ToolIdentity::is_non_cacheable_goat);
            let mut approval_options = self.flavor.approval_options(&answerable_params);
            if suppress_session {
                approval_options.retain(|opt| {
                    !matches!(
                        opt.decision,
                        goat2_contracts::ApprovalDecision::AcceptForSession
                    )
                });
            }
            let item = self.request_item(
                &mut state,
                &turn_id,
                &key,
                TurnItemBody::ApprovalRequest {
                    request_id: RequestId::new(key.as_str()),
                    request_kind,
                    prompt: Some(title.clone()),
                    // The identity the approval is for (P2-B); an ordinary approval shows none.
                    reason: identity
                        .as_ref()
                        .map(approval_identity::ToolIdentity::label),
                    options: Some(approval_options),
                },
            );
            state.pending.insert(
                key.clone(),
                Pending::Permission {
                    responder,
                    options,
                    identity: identity.map(|identity| PermissionIdentity {
                        session: call_session,
                        identity,
                        recorded,
                    }),
                    suppress_session,
                    execute_turn: (kind.as_deref() == Some("execute")).then(|| turn_id.clone()),
                },
            );
            out.push(EngineEvent::RequestOpened {
                turn_id,
                key,
                item_id: tool_item,
                kind: RequestKind::Approval,
                summary: title,
                item: Some(Box::new(item)),
            });
        }
        for event in out {
            emit(self, event);
        }
    }

    /// Refuse an approval whose tool cannot be established (P2-B): the agent gets its decline
    /// option (cancelled when it lists none) and the turn shows why.
    fn refuse_permission(&self, reason: &str, options: &[Value], responder: ValueResponder) {
        // Shown and recorded before the agent hears the refusal, which may end the turn.
        self.identity_notice(reason);
        if let Some(turn) = self.state.lock().expect("state").turn.as_mut() {
            turn.record_permission_decline(Some(reason.to_owned()));
        }
        let response = self
            .flavor
            .permission_option_id(options, PermissionChoice::Decline)
            .map(|id| selected(&id))
            .unwrap_or_else(cancelled);
        let _ = responder.respond(response);
    }

    fn identity_notice(&self, reason: &str) {
        let mut out = Vec::new();
        if let Some(turn) = self.state.lock().expect("state").turn.as_mut() {
            turn.projector.notice(
                format!(
                    "GOAT refused a tool approval because it could not confirm which tool it was for: {reason}."
                ),
                true,
                &mut out,
            );
        }
        for event in out {
            emit(self, event);
        }
    }

    fn request_item(
        &self,
        state: &mut State,
        turn_id: &str,
        key: &str,
        body: TurnItemBody,
    ) -> TurnItem {
        let now = rfc3339_ms(now_ms());
        let ordinal = state
            .turn
            .as_ref()
            .map(|t| t.projector.next_ordinal())
            .unwrap_or(state.ordinal);
        TurnItem {
            id: ItemId::new(format!("{turn_id}:request:{key}")),
            thread_id: self.thread_id.clone(),
            run_id: None,
            provider_thread_id: Some(self.session_id()),
            provider_turn_id: Some(turn_id.to_owned()),
            native_item_ref: None,
            parent_item_id: None,
            ordinal,
            status: TurnItemStatus::Waiting,
            title: None,
            started_at: Some(now.clone()),
            completed_at: None,
            updated_at: now,
            body,
        }
    }

    /// v1 `requestUserInput` for a flavor's extension request: open a question on the turn and keep
    /// the agent's request until the person answers; outside a turn it is dismissed.
    fn on_ext_question(
        &self,
        native_id: String,
        summary: String,
        questions: Vec<goat2_contracts::UserInputQuestion>,
        answer: ExtAnswer,
        provider_native: bool,
        responder: ValueResponder,
    ) {
        let mut out = Vec::new();
        {
            let mut state = self.state.lock().expect("state");
            let Some(turn_id) = state.turn.as_ref().map(|t| t.turn_id.clone()) else {
                drop(state);
                let _ = responder.respond(answer(None));
                return;
            };
            if let Some(turn) = state.turn.as_mut() {
                turn.projector.close_segments(&mut out);
            }
            // An id the agent reuses while its first request is open gets a unique key, so it
            // never replaces that request (final review 7-1 finding 3).
            let mut key = format!("question:{native_id}");
            if state.pending.contains_key(&key) {
                state.request_counter += 1;
                key = format!("{key}:{}", state.request_counter);
            }
            let item = self.request_item(
                &mut state,
                &turn_id,
                &key,
                TurnItemBody::UserInputRequest {
                    restart_message_eligible: (!provider_native
                        && !questions.is_empty()
                        && questions.iter().all(|q| !q.question.trim().is_empty()))
                    .then_some(true),
                    request_id: RequestId::new(key.as_str()),
                    questions,
                },
            );
            state
                .pending
                .insert(key.clone(), Pending::ExtQuestion { responder, answer });
            out.push(EngineEvent::RequestOpened {
                turn_id,
                key,
                item_id: None,
                kind: RequestKind::Question,
                summary,
                item: Some(Box::new(item)),
            });
        }
        for event in out {
            emit(self, event);
        }
    }

    fn on_elicitation(&self, params: Value, responder: ValueResponder, nested: bool) {
        let provider_native = self.provider_native_request(&params);
        let respond = |responder: ValueResponder, response: Value| {
            let value = if nested {
                json!({ "action": response })
            } else {
                response
            };
            let _ = responder.respond(value);
        };
        let mode = params.get("mode").and_then(Value::as_str).unwrap_or("form");
        let message = text_field(&params, "message").unwrap_or_default();
        let policy = self.policy.lock().expect("policy").clone();
        let native_id = text_field(&params, "elicitationId");
        if let Some(disposition) =
            mcp_tool_approval_elicitation_disposition(&policy, &params, native_id.as_deref())
            && disposition == Disposition::Allow
        {
            respond(responder, json!({"action": "accept", "content": {}}));
            return;
        }
        let mut out = Vec::new();
        {
            let mut state = self.state.lock().expect("state");
            let Some(turn_id) = state.turn.as_ref().map(|t| t.turn_id.clone()) else {
                drop(state);
                if mode == "url" {
                    // A probe with a URL sign-in handler holds the request open until the person
                    // answers (v1 probe.ts:466-487).
                    if self.probe
                        && let Some(handler) = self.url_auth.clone()
                        && let Some(action) = probe_url_auth_action(&params, &message)
                    {
                        self.auth_required(Some(action.url.clone()), Some(message));
                        let wait = tokio::spawn(async move {
                            let accepted = handler(action).await;
                            let answer = json!(if accepted { "accept" } else { "decline" });
                            let _ = responder.respond(if nested {
                                json!({ "action": { "action": answer } })
                            } else {
                                json!({ "action": answer })
                            });
                        });
                        self.url_auth_waits
                            .lock()
                            .expect("url auth waits")
                            .push(wait.abort_handle());
                        return;
                    }
                    // Outside a turn: the link goes to the host's session sign-in (kept in memory
                    // only) and the agent is told the person has it. A probe declines: nobody can
                    // consent there (v1 probe.ts:440-466 without a coordinator).
                    let url = text_field(&params, "url");
                    let action = if self.probe || url.is_none() {
                        "decline"
                    } else {
                        "accept"
                    };
                    self.auth_required(url, Some(message));
                    respond(responder, json!({ "action": action }));
                } else {
                    respond(responder, json!({"action": "cancel"}));
                }
                return;
            };
            if let Some(turn) = state.turn.as_mut() {
                turn.projector.close_segments(&mut out);
            }
            state.request_counter += 1;
            let key = match &native_id {
                // A reused id while the first is open gets a unique key (final review 7-1 finding 3).
                Some(id) if state.pending.contains_key(&format!("elicitation:{id}")) => {
                    format!("elicitation:{id}:{}", state.request_counter)
                }
                Some(id) => format!("elicitation:{id}"),
                None => format!("elicitation:{}", state.request_counter),
            };
            if mode == "url" {
                // v1 registry onUrlElicitation (adapter.ts:5329-5362, coordinator
                // requestUrlAuthentication): the agent's request stays open until the person
                // accepts or declines. The link goes only through AuthRequired, which the host
                // keeps in memory (SigninLink: links carry one-time codes and never enter the
                // thread log); its key is this request, answered by answer_request(key,
                // Accept | Decline) (engine-api step 3a). It names the turn, so the host ties it to
                // the run and declines it when the run ends (lane C): the agent then hears decline
                // and no session-level sign-in is left waiting.
                let Some(url) = text_field(&params, "url") else {
                    drop(state);
                    for event in out {
                        emit(self, event);
                    }
                    respond(responder, json!({"action": "decline"}));
                    return;
                };
                state.pending.insert(
                    key.clone(),
                    Pending::Elicitation {
                        responder,
                        form: None,
                        nested,
                    },
                );
                drop(state);
                for event in out {
                    emit(self, event);
                }
                emit(
                    self,
                    EngineEvent::AuthRequired {
                        turn_id: Some(turn_id),
                        url: Some(url),
                        message: if message.is_empty() {
                            format!("Sign in to {} to continue.", self.flavor.driver())
                        } else {
                            message
                        },
                        key: Some(key),
                    },
                );
                return;
            }
            let schema = params
                .get("requestedSchema")
                .cloned()
                .unwrap_or(Value::Null);
            // v1 adapter.ts:5367-5388: the flavor's own form first, then the generic mapping
            // (Devin's `cognition.ai/allowOther` lets a single choice take free text).
            let allow_other = params
                .get("_meta")
                .and_then(|m| m.get("cognition.ai/allowOther"))
                == Some(&Value::Bool(true));
            let form = match self.flavor.extract_elicitation_form(&params) {
                Some(native) => Some(QuestionForm::Native(
                    with_optional_choices(native, &schema),
                    required_ids(&schema),
                )),
                None => {
                    parse_elicitation_form(&schema, &message, allow_other).map(QuestionForm::Parsed)
                }
            };
            let Some(form) = form else {
                drop(state);
                for event in out {
                    emit(self, event);
                }
                respond(responder, json!({"action": "decline"}));
                return;
            };
            let questions = match &form {
                QuestionForm::Parsed(form) => form.questions.clone(),
                QuestionForm::Native(form, _) => form.questions.clone(),
            };
            let item = self.request_item(
                &mut state,
                &turn_id,
                &key,
                TurnItemBody::UserInputRequest {
                    restart_message_eligible: (!provider_native
                        && !questions.is_empty()
                        && questions.iter().all(|q| !q.question.trim().is_empty()))
                    .then_some(true),
                    request_id: RequestId::new(key.as_str()),
                    questions,
                },
            );
            state.pending.insert(
                key.clone(),
                Pending::Elicitation {
                    responder,
                    form: Some(form),
                    nested,
                },
            );
            out.push(EngineEvent::RequestOpened {
                turn_id,
                key,
                item_id: None,
                kind: RequestKind::Question,
                summary: if message.is_empty() {
                    "The agent has a question".into()
                } else {
                    message
                },
                item: Some(Box::new(item)),
            });
        }
        for event in out {
            emit(self, event);
        }
    }

    /// Answer every open request as cancelled (ACP: a cancelled prompt cancels its requests).
    fn cancel_pending(&self, state: &mut State, out: &mut Vec<EngineEvent>) {
        for (key, pending) in state.pending.drain() {
            match pending {
                Pending::Permission { responder, .. } => {
                    let _ = responder.respond(cancelled());
                }
                Pending::Elicitation {
                    responder, nested, ..
                } => {
                    let response = json!({"action": "cancel"});
                    let _ = responder.respond(if nested {
                        json!({ "action": response })
                    } else {
                        response
                    });
                }
                Pending::ExtQuestion { responder, answer } => {
                    let _ = responder.respond(answer(None));
                }
            }
            out.push(EngineEvent::RequestClosed { key });
        }
    }

    // ---- turns ---------------------------------------------------------------------------

    /// The prompt of `turn_id` answered (or failed). Settles the turn unless a later prompt took over.
    /// Returns whether the answer was the turn's (it settled the turn, or the turn now waits for
    /// its background work with this answer).
    fn settle(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        result: Result<Value, String>,
    ) -> bool {
        {
            let mut guard = self.state.lock().expect("state");
            let state = &mut *guard;
            let Some(turn) = state.turn.as_ref() else {
                return false;
            };
            if turn.turn_id != turn_id
                || turn.prompt_seq != prompt_seq
                || turn.prompt_settled.is_some()
            {
                return false;
            }
            // v1 `deferFinalizeForBackgroundWork`: a finished prompt with background tasks or
            // subagents still running keeps the turn open until they end.
            let finished = match &result {
                Ok(response) => {
                    let stop = response
                        .get("stopReason")
                        .and_then(Value::as_str)
                        .unwrap_or("end_turn");
                    stop != "cancelled" && unfinished_stop_message(stop).is_none()
                }
                Err(_) => false,
            };
            if finished && !turn.interrupted {
                let defers = self
                    .init
                    .get()
                    .is_some_and(|init| self.flavor.defers_finalize_for_initialized_agent(init));
                // GOAT 1 #3822: a command the agent handed to a native background task holds the
                // run open after `end_turn` until the task reports, on every flavor; running
                // subagents hold it only where the flavor defers.
                let background_only = !defers
                    && (turn.projector.has_deferred_background_work()
                        || awaits_background_command_report(turn));
                if background_only || (defers && deferred_work(state, turn)) {
                    let turn = state.turn.as_mut().expect("turn");
                    turn.background_only_deferral = background_only;
                    turn.prompt_settled = Some(result);
                    let completed_steers = if turn.permission_decline_without_reply().is_some() {
                        Vec::new()
                    } else {
                        std::mem::take(&mut turn.steered_inputs)
                    };
                    if background_only {
                        turn.background_hold_armed = true;
                        turn.last_deferred_update = std::time::Instant::now();
                        drop(guard);
                        if !completed_steers.is_empty() {
                            emit(
                                self,
                                EngineEvent::SteerUpdated {
                                    turn_id: turn_id.to_owned(),
                                    input_ids: completed_steers,
                                    status: SteerStatus::Completed,
                                },
                            );
                        }
                        self.arm_background_hold(turn_id.to_owned(), prompt_seq);
                        return true;
                    }
                    drop(guard);
                    if !completed_steers.is_empty() {
                        emit(
                            self,
                            EngineEvent::SteerUpdated {
                                turn_id: turn_id.to_owned(),
                                input_ids: completed_steers,
                                status: SteerStatus::Completed,
                            },
                        );
                    }
                    return true;
                }
            }
        }
        self.finalize(turn_id, prompt_seq, result)
    }

    /// v1 `makeRearmDeferredFinalize` / `makeDeferredFinalizeScheduler` (deferredBackground.ts:
    /// 131-181, 224-233): once a deferred turn's background work has ended, finish it after the
    /// debounce unless another update arrives first.
    fn rearm_deferred_finalize(self: &Arc<Self>) {
        let (turn_id, prompt_seq, generation) = {
            let mut guard = self.state.lock().expect("state");
            let state = &mut *guard;
            let Some(turn) = state.turn.as_ref() else {
                return;
            };
            if turn.prompt_settled.is_none() || turn.interrupted {
                return;
            }
            if deferred_work(state, turn) {
                if turn.background_only_deferral && !turn.background_hold_armed {
                    let turn = state.turn.as_mut().expect("turn");
                    turn.background_hold_armed = true;
                    turn.last_deferred_update = std::time::Instant::now();
                    let (turn_id, prompt_seq) = (turn.turn_id.clone(), turn.prompt_seq);
                    drop(guard);
                    self.arm_background_hold(turn_id, prompt_seq);
                }
                return;
            }
            let turn = state.turn.as_mut().expect("turn");
            turn.finalize_generation += 1;
            (
                turn.turn_id.clone(),
                turn.prompt_seq,
                turn.finalize_generation,
            )
        };
        let shared = Arc::clone(self);
        let debounce = self.deferred_finalize;
        tokio::spawn(async move {
            // The debounce is v1's settling window, not a synchronization: a newer update bumps the
            // generation and this run does nothing.
            if !debounce.is_zero() {
                tokio::time::sleep(debounce).await;
            }
            let result = {
                let state = shared.state.lock().expect("state");
                match state.turn.as_ref() {
                    Some(turn)
                        if turn.turn_id == turn_id
                            && turn.prompt_seq == prompt_seq
                            && turn.finalize_generation == generation
                            && !turn.interrupted
                            && !deferred_work(&state, turn) =>
                    {
                        turn.prompt_settled.clone()
                    }
                    _ => None,
                }
            };
            if let Some(result) = result {
                shared.finalize_deferred(&turn_id, prompt_seq, generation, result);
            }
        });
    }

    /// v1 Antigravity `postSettleCommandHold` (`AntigravityAdapterV2.ts:266-271`,
    /// `deferredBackground.ts:183-220`): a finished prompt held only for native background
    /// commands ends after [Self::background_command_hold] without any update, as done, with a
    /// notice, when agy never reports the command's end.
    fn arm_background_hold(self: &Arc<Self>, turn_id: String, prompt_seq: u64) {
        let shared = Arc::clone(self);
        let hold = self.background_command_hold;
        tokio::spawn(async move {
            loop {
                let wait = {
                    let mut guard = shared.state.lock().expect("state");
                    let state = &mut *guard;
                    let Some(turn) = state.turn.as_mut() else {
                        return;
                    };
                    if turn.turn_id != turn_id
                        || turn.prompt_seq != prompt_seq
                        || turn.prompt_settled.is_none()
                        || turn.interrupted
                    {
                        return;
                    }
                    if !deferred_work(state, state.turn.as_ref().expect("turn")) {
                        // Ended normally; the deferred finalize owns it. A later hold re-arms.
                        state.turn.as_mut().expect("turn").background_hold_armed = false;
                        return;
                    }
                    let turn = state.turn.as_mut().expect("turn");
                    let left = hold.saturating_sub(turn.last_deferred_update.elapsed());
                    if left.is_zero() {
                        // Nothing will report these commands any more: end the run with them.
                        let mut out = Vec::new();
                        turn.projector.notice(
                            format!(
                                "No update for {} min while waiting for a background command to report; the turn ended without its result.",
                                hold.as_secs().div_ceil(60)
                            ),
                            true,
                            &mut out,
                        );
                        for task in std::mem::take(&mut turn.background_command_tasks) {
                            turn.projector.background_task(
                                &task,
                                BackgroundStatus::Completed,
                                None,
                                &mut out,
                            );
                        }
                        turn.unnamed_background_command_tasks.clear();
                        turn.projector.end_background_tasks(&mut out);
                        let result = turn.prompt_settled.clone();
                        drop(guard);
                        for event in out {
                            emit(&shared, event);
                        }
                        if let Some(result) = result {
                            shared.finalize(&turn_id, prompt_seq, result);
                        }
                        return;
                    }
                    left
                };
                tokio::time::sleep(wait).await;
            }
        });
    }

    /// Arm (or cancel) the idle turn-settlement watchdog when the flavor opts into
    /// [AcpFlavor::idle_turn_settlement]. Every active update resets the timer so streaming never
    /// triggers it; when `idle_settlement_plan` returns a plan, the turn either settles cleanly as
    /// `Done` (Tier 1: native turn-holding `schedule` call) or fails with an explicit warning
    /// notice (Tier 2: long silence timeout), and the wedged agent process is recycled so queued
    /// follow-ups run on a fresh resumed session.
    fn rearm_idle_settlement(self: &Arc<Self>) {
        if self.idle_turn_settlement.is_none() {
            return;
        }
        let armed = {
            let mut guard = self.state.lock().expect("state");
            let state = &mut *guard;
            let Some(turn) = state.turn.as_ref() else {
                return;
            };
            let plan = idle_settlement_plan(self.idle_turn_settlement, state, turn);
            let turn = state.turn.as_mut().expect("turn");
            if let Some(prev) = turn.idle_timer.take() {
                prev.abort();
            }
            turn.idle_generation += 1;
            plan.map(|plan| {
                (
                    turn.turn_id.clone(),
                    turn.prompt_seq,
                    turn.idle_generation,
                    plan,
                )
            })
        };
        let Some((turn_id, prompt_seq, generation, plan)) = armed else {
            return;
        };
        let shared = Arc::clone(self);
        let task_turn_id = turn_id.clone();
        let handle = tokio::spawn(async move {
            if !plan.delay.is_zero() {
                tokio::time::sleep(plan.delay).await;
            }
            if plan.outcome == IdleOutcome::Done {
                shared
                    .capture_transcript_usage_before_settle(&task_turn_id, prompt_seq)
                    .await;
            }
            shared.finalize_idle(&task_turn_id, prompt_seq, generation, plan.outcome);
        });
        let mut state = self.state.lock().expect("state");
        if let Some(turn) = state.turn.as_mut()
            && turn.turn_id == turn_id
            && turn.prompt_seq == prompt_seq
            && turn.idle_generation == generation
        {
            turn.idle_timer = Some(handle.abort_handle());
        } else {
            handle.abort();
        }
    }

    /// Atomically verify that the idle watchdog generation is still current and the settlement
    /// plan still matches, then finish the turn, emit all turn events BEFORE cancelling/killing
    /// the agent process, and mark `closing` before `TurnFinished` so the host recycles the
    /// session cleanly on the next turn.
    fn finalize_idle(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        generation: u64,
        expected_outcome: IdleOutcome,
    ) -> bool {
        let mut out = Vec::new();
        let terminate_reason;
        {
            let mut guard = self.state.lock().expect("state");
            let state = &mut *guard;
            let plan = state.turn.as_ref().and_then(|turn| {
                (turn.turn_id == turn_id
                    && turn.prompt_seq == prompt_seq
                    && turn.idle_generation == generation)
                    .then(|| idle_settlement_plan(self.idle_turn_settlement, state, turn))
                    .flatten()
            });
            let Some(plan) = plan else {
                return false;
            };
            if plan.outcome != expected_outcome {
                return false;
            }
            // Mark closing before emitting TurnFinished so the host drops this wedged process
            // instead of racing a queued EngineEvent::Exited on the next turn.
            self.closing.store(true, Ordering::SeqCst);
            let turn = state.turn.as_mut().expect("turn");
            let (outcome, item_status, turn_succeeded) = match plan.outcome {
                IdleOutcome::Done => {
                    terminate_reason =
                        "recycled ACP session after idle schedule turn completion".to_owned();
                    let (outcome, item_status) = turn.resolve_done_outcome();
                    let turn_succeeded = matches!(outcome, TurnOutcome::Done);
                    (outcome, item_status, turn_succeeded)
                }
                IdleOutcome::SilenceTimeout(delay) => {
                    let reason = silence_timeout_message(self.flavor.driver(), delay);
                    turn.projector.notice(reason.clone(), true, &mut out);
                    terminate_reason = reason.clone();
                    (
                        TurnOutcome::Failed { reason },
                        TurnItemStatus::Failed,
                        false,
                    )
                }
            };
            state.subagents.release_held_tools(&mut turn.projector);
            turn.projector.finish(item_status, &mut out);
            state.subagents.turn_settled(
                self.flavor.as_ref(),
                turn_id,
                turn_succeeded,
                false,
                &mut out,
            );
            let turn = state.turn.as_mut().expect("turn");
            if let Some(abort) = turn.prompt_abort.take() {
                abort.abort();
            }
            state.emit_turn_token_usage(turn_id, None, &mut out);
            let turn = state.turn.as_mut().expect("turn");
            let steered_inputs = std::mem::take(&mut turn.steered_inputs);
            if !steered_inputs.is_empty() {
                let status = match &outcome {
                    TurnOutcome::Done => SteerStatus::Completed,
                    TurnOutcome::Interrupted => SteerStatus::Cancelled {
                        reason: "turn interrupted before steered prompt finished".into(),
                    },
                    TurnOutcome::Failed { reason } => SteerStatus::Cancelled {
                        reason: reason.clone(),
                    },
                };
                out.push(EngineEvent::SteerUpdated {
                    turn_id: turn_id.to_owned(),
                    input_ids: steered_inputs,
                    status,
                });
            }
            let ordinal = turn.projector.next_ordinal();
            let _ = turn.settled_tx.send(true);
            state.ordinal = ordinal;
            state.turn = None;
            self.cancel_pending(state, &mut out);
            out.push(EngineEvent::TurnFinished {
                turn_id: turn_id.to_owned(),
                outcome,
            });
        }
        // Emit all turn events (notice, completed/failed items, TurnFinished) before cancelling or
        // killing the child so a fast process exit can never emit EngineEvent::Exited first.
        for event in out {
            emit(self, event);
        }
        let mut cancel = CancelNotification::new(self.session_id());
        if let Some(meta) = meta_of(self.flavor.cancel_meta()) {
            cancel = cancel.meta(meta);
        }
        let _ = self.notify("session/cancel", json_or_null(&cancel));
        self.terminate(terminate_reason);
        true
    }

    /// Arm (or cancel) the transcript fast-`DONE` settlement watchdog when the flavor opts into
    /// [AcpFlavor::transcript_settlement] and the session has an inspectable transcript.
    ///
    /// After assistant output goes quiet for `settle_delay` (`3s`), polls the session transcript
    /// off the async runtime (and fallback polls every `poll_interval` (`10s`) up to `ceiling`
    /// (`30s`)). Never settles while any foreground tool, native `schedule` call, pending request,
    /// subagent, deferred work, tracked background command task, open reasoning, or unfinished
    /// markdown is active.
    fn rearm_transcript_settlement(self: &Arc<Self>) {
        if self.transcript_settlement.is_none() {
            return;
        }
        let armed = {
            let mut guard = self.state.lock().expect("state");
            let state = &mut *guard;
            let Some(turn) = state.turn.as_ref() else {
                return;
            };
            let policy = can_fast_settle_from_transcript(self.transcript_settlement, state, turn);
            let turn = state.turn.as_mut().expect("turn");
            if let Some(prev) = turn.transcript_timer.take() {
                prev.abort();
            }
            turn.transcript_generation += 1;
            policy.map(|policy| {
                (
                    turn.turn_id.clone(),
                    turn.prompt_seq,
                    turn.transcript_generation,
                    policy,
                )
            })
        };
        let Some((turn_id, prompt_seq, generation, policy)) = armed else {
            return;
        };
        let shared = Arc::clone(self);
        let task_turn_id = turn_id.clone();
        let session_id = self.session_id();
        let handle = tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + policy.ceiling;
            let first_wait = policy.settle_delay.min(policy.ceiling);
            if !first_wait.is_zero() {
                tokio::time::sleep(first_wait).await;
            }
            loop {
                let baseline = {
                    let state = shared.state.lock().expect("state");
                    state.turn.as_ref().and_then(|turn| {
                        (turn.turn_id == task_turn_id
                            && turn.prompt_seq == prompt_seq
                            && turn.transcript_generation == generation)
                            .then(|| {
                                can_fast_settle_from_transcript(
                                    shared.transcript_settlement,
                                    &state,
                                    turn,
                                )
                                .and(turn.transcript_baseline)
                            })
                            .flatten()
                    })
                };
                let Some(baseline) = baseline else {
                    return;
                };
                let flavor = Arc::clone(&shared.flavor);
                let sid = session_id.clone();
                let inspected = tokio::task::spawn_blocking(move || {
                    flavor.inspect_session_transcript(&sid, baseline)
                })
                .await
                .ok()
                .flatten();
                if let Some(info) = inspected
                    && info.turn_done
                {
                    let usage = info.has_turn_usage.then_some(info.usage).flatten();
                    shared.finalize_transcript_done(&task_turn_id, prompt_seq, generation, usage);
                    return;
                }
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    return;
                }
                let remaining = deadline.saturating_duration_since(now);
                let step = if policy.poll_interval.is_zero() {
                    remaining
                } else {
                    policy.poll_interval.min(remaining)
                };
                if step.is_zero() {
                    return;
                }
                tokio::time::sleep(step).await;
            }
        });
        let mut state = self.state.lock().expect("state");
        if let Some(turn) = state.turn.as_mut()
            && turn.turn_id == turn_id
            && turn.prompt_seq == prompt_seq
            && turn.transcript_generation == generation
        {
            turn.transcript_timer = Some(handle.abort_handle());
        } else {
            handle.abort();
        }
    }

    /// Atomically verify that the transcript watchdog generation is still current and all
    /// in-flight safety guards still hold, then emit `TokenUsage` (if available) + all turn
    /// completion events BEFORE cancelling/recycling the still-open ACP session.
    fn finalize_transcript_done(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        generation: u64,
        usage: Option<ThreadTokenUsageSnapshot>,
    ) -> bool {
        let mut out = Vec::new();
        {
            let mut guard = self.state.lock().expect("state");
            let state = &mut *guard;
            let ready = state.turn.as_ref().is_some_and(|turn| {
                turn.turn_id == turn_id
                    && turn.prompt_seq == prompt_seq
                    && turn.transcript_generation == generation
                    && can_fast_settle_from_transcript(self.transcript_settlement, state, turn)
                        .is_some()
            });
            if !ready {
                return false;
            }
            // Mark closing before emitting TurnFinished so the host recycles this wedged process
            // cleanly on the next turn without racing EngineEvent::Exited.
            self.closing.store(true, Ordering::SeqCst);
            let turn = state.turn.as_mut().expect("turn");
            let (outcome, item_status) = turn.resolve_done_outcome();
            let turn_succeeded = matches!(outcome, TurnOutcome::Done);
            state.subagents.release_held_tools(&mut turn.projector);
            turn.projector.finish(item_status, &mut out);
            state.subagents.turn_settled(
                self.flavor.as_ref(),
                turn_id,
                turn_succeeded,
                false,
                &mut out,
            );
            let turn = state.turn.as_mut().expect("turn");
            if let Some(abort) = turn.prompt_abort.take() {
                abort.abort();
            }
            state.emit_turn_token_usage(turn_id, usage, &mut out);
            let turn = state.turn.as_mut().expect("turn");
            let steered_inputs = std::mem::take(&mut turn.steered_inputs);
            if !steered_inputs.is_empty() {
                let status = match &outcome {
                    TurnOutcome::Done => SteerStatus::Completed,
                    TurnOutcome::Interrupted => SteerStatus::Cancelled {
                        reason: "turn interrupted before steered prompt finished".into(),
                    },
                    TurnOutcome::Failed { reason } => SteerStatus::Cancelled {
                        reason: reason.clone(),
                    },
                };
                out.push(EngineEvent::SteerUpdated {
                    turn_id: turn_id.to_owned(),
                    input_ids: steered_inputs,
                    status,
                });
            }
            let ordinal = turn.projector.next_ordinal();
            let _ = turn.settled_tx.send(true);
            state.ordinal = ordinal;
            state.turn = None;
            self.cancel_pending(state, &mut out);
            out.push(EngineEvent::TurnFinished {
                turn_id: turn_id.to_owned(),
                outcome,
            });
        }
        // Emit all turn events (items, TokenUsage, TurnFinished) before cancelling/killing the
        // child so EngineEvent::Exited can never overtake turn completion.
        for event in out {
            emit(self, event);
        }
        let mut cancel = CancelNotification::new(self.session_id());
        if let Some(meta) = meta_of(self.flavor.cancel_meta()) {
            cancel = cancel.meta(meta);
        }
        let _ = self.notify("session/cancel", json_or_null(&cancel));
        self.terminate("recycled ACP session after transcript DONE settlement".into());
        true
    }

    /// Read session transcript token usage off the async runtime before normal turn settlement so
    /// `finalize` / `finalize_idle` can emit `EngineEvent::TokenUsage` once without blocking the
    /// Tokio worker.
    async fn capture_transcript_usage_before_settle(&self, turn_id: &str, prompt_seq: u64) {
        let baseline = {
            let state = self.state.lock().expect("state");
            state.turn.as_ref().and_then(|turn| {
                (turn.turn_id == turn_id
                    && turn.prompt_seq == prompt_seq
                    && !turn.token_usage_emitted
                    && turn.pending_token_usage.is_none())
                .then_some(turn.transcript_baseline)
                .flatten()
            })
        };
        let Some(baseline) = baseline else {
            return;
        };
        let flavor = Arc::clone(&self.flavor);
        let session_id = self.session_id();
        let usage = tokio::task::spawn_blocking(move || {
            flavor
                .inspect_session_transcript(&session_id, baseline)
                .filter(|info| info.has_turn_usage)
                .and_then(|info| info.usage)
        })
        .await
        .ok()
        .flatten();
        if let Some(usage) = usage {
            let mut state = self.state.lock().expect("state");
            if let Some(turn) = state.turn.as_mut()
                && turn.turn_id == turn_id
                && turn.prompt_seq == prompt_seq
                && !turn.token_usage_emitted
            {
                turn.pending_token_usage = Some(usage);
            }
        }
    }

    /// End the turn with its prompt's answer. Returns whether it ended the turn.
    fn finalize_deferred(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        generation: u64,
        result: Result<Value, String>,
    ) -> bool {
        self.finalize_checked(turn_id, prompt_seq, Some(generation), result)
    }

    fn finalize(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        result: Result<Value, String>,
    ) -> bool {
        self.finalize_checked(turn_id, prompt_seq, None, result)
    }

    fn finalize_checked(
        self: &Arc<Self>,
        turn_id: &str,
        prompt_seq: u64,
        generation: Option<u64>,
        result: Result<Value, String>,
    ) -> bool {
        let mut out = Vec::new();
        let mut restart = false;
        {
            let mut guard = self.state.lock().expect("state");
            let state = &mut *guard;
            if let Some(generation) = generation
                && state.turn.as_ref().is_none_or(|turn| {
                    turn.finalize_generation != generation
                        || turn.interrupted
                        || deferred_work(state, turn)
                })
            {
                return false;
            }
            let Some(turn) = state.turn.as_mut() else {
                return false;
            };
            if turn.turn_id != turn_id || turn.prompt_seq != prompt_seq {
                return false;
            }
            let interrupted = turn.interrupted;
            let (outcome, tool_status) = match &result {
                Ok(response) => {
                    let stop = response
                        .get("stopReason")
                        .and_then(Value::as_str)
                        .unwrap_or("end_turn");
                    if interrupted || stop == "cancelled" {
                        (TurnOutcome::Interrupted, TurnItemStatus::Interrupted)
                    } else if let Some(message) = unfinished_stop_message(stop) {
                        turn.projector.notice(message.to_owned(), true, &mut out);
                        (
                            TurnOutcome::Failed {
                                reason: message.to_owned(),
                            },
                            TurnItemStatus::Failed,
                        )
                    } else {
                        turn.resolve_done_outcome()
                    }
                }
                Err(_) if interrupted => (TurnOutcome::Interrupted, TurnItemStatus::Interrupted),
                Err(reason) => (
                    TurnOutcome::Failed {
                        reason: reason.clone(),
                    },
                    TurnItemStatus::Failed,
                ),
            };
            let preserve_runtime = turn.preserve_runtime;
            state.subagents.release_held_tools(&mut turn.projector);
            turn.projector.finish(tool_status, &mut out);
            state.subagents.turn_settled(
                self.flavor.as_ref(),
                turn_id,
                matches!(outcome, TurnOutcome::Done),
                preserve_runtime,
                &mut out,
            );
            let turn = state.turn.as_mut().expect("turn");
            if let Some(abort) = turn.prompt_abort.take() {
                abort.abort();
            }
            state.emit_turn_token_usage(turn_id, None, &mut out);
            let turn = state.turn.as_mut().expect("turn");
            let steered_inputs = std::mem::take(&mut turn.steered_inputs);
            if !steered_inputs.is_empty() {
                let status = match &outcome {
                    TurnOutcome::Done => SteerStatus::Completed,
                    TurnOutcome::Interrupted => SteerStatus::Cancelled {
                        reason: "turn interrupted before steered prompt finished".into(),
                    },
                    TurnOutcome::Failed { reason } => SteerStatus::Cancelled {
                        reason: reason.clone(),
                    },
                };
                out.push(EngineEvent::SteerUpdated {
                    turn_id: turn_id.to_owned(),
                    input_ids: steered_inputs,
                    status,
                });
            }
            let ordinal = turn.projector.next_ordinal();
            let _ = turn.settled_tx.send(true);
            state.ordinal = ordinal;
            state.turn = None;
            self.cancel_pending(state, &mut out);
            if interrupted && self.flavor.restart_after_interrupt() && !preserve_runtime {
                restart = true;
                self.closing.store(true, Ordering::SeqCst);
            }
            out.push(EngineEvent::TurnFinished {
                turn_id: turn_id.to_owned(),
                outcome,
            });
        }
        for event in out {
            emit(self, event);
        }
        if restart {
            // v1 `restartRuntimeAfterInterrupt`: the next turn starts a fresh process.
            let shared = Arc::clone(self);
            tokio::spawn(async move {
                shared.force_stop("restart after interrupt".into()).await;
            });
        }
        true
    }

    /// The prompt's content blocks, and whether `preamble` went in front of them.
    fn prompt_blocks(
        &self,
        inputs: &[EngineInput],
        preamble: Option<String>,
    ) -> Result<(Vec<ContentBlock>, bool), String> {
        let init = self.init.get().cloned().unwrap_or_default();
        let resolve =
            |a: &ChatAttachment| self.resolver.as_ref().and_then(|r| r(&self.thread_id, a));
        let mut text = inputs
            .iter()
            .map(|i| i.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        text = self.flavor.rewrite_user_text(text);
        let attachments: Vec<&ChatAttachment> =
            inputs.iter().flat_map(|i| i.attachments.iter()).collect();
        // v1 providerMessageTextWithAttachmentPaths (attachmentPrompt.ts:154-176).
        for attachment in &attachments {
            let kind = match attachment.kind {
                ChatAttachmentType::Image => "image",
                ChatAttachmentType::File => "file",
                ChatAttachmentType::Unknown(ref kind) => {
                    return Err(format!("Unsupported attachment type: {kind}"));
                }
            };
            let context = match resolve(attachment) {
                Some(path) => format!(
                    "[Attached {kind} \"{}\" is saved at: {}]",
                    attachment.name,
                    path.display()
                ),
                None => format!(
                    "[Attached {kind} \"{}\" is unavailable: could not resolve a saved path for attachment '{}'.]",
                    attachment.name, attachment.id
                ),
            };
            text = if text.is_empty() {
                context
            } else {
                format!("{text}\n\n{context}")
            };
        }
        let mut blocks = Vec::new();
        // Slash commands must stay first: v1 acpAppContext.ts:63-64 skips the context for them and
        // does not commit it, so the next prompt still carries it (final review finding 10).
        let mut sent_preamble = false;
        if let Some(preamble) = preamble.filter(|p| !p.trim().is_empty())
            && !text.trim_start().starts_with('/')
        {
            blocks.push(ContentBlock::Text(TextContent::new(preamble)));
            sent_preamble = true;
        }
        if !text.is_empty() {
            blocks.push(ContentBlock::Text(TextContent::new(text)));
        }
        let resolved: Vec<(&ChatAttachment, Option<PathBuf>)> =
            attachments.iter().map(|a| (*a, resolve(a))).collect();
        {
            // The agent may read what was attached to it, and no other saved file.
            let mut files = self.attachment_files.lock().expect("attachments");
            for path in resolved.iter().filter_map(|(_, path)| path.clone()) {
                if !files.contains(&path) {
                    files.push(path);
                }
            }
            let excess = files.len().saturating_sub(MAX_READABLE_ATTACHMENTS);
            files.drain(..excess);
        }
        let prompt_attachments: Vec<PromptAttachment<'_>> = resolved
            .iter()
            .map(|(attachment, path)| PromptAttachment {
                attachment,
                path: path.as_deref(),
            })
            .collect();
        let config_options = self.state.lock().expect("state").config_options.clone();
        if let Some(result) =
            self.flavor
                .prompt_attachment_blocks(&init, &config_options, &prompt_attachments)
        {
            for value in result? {
                blocks.push(
                    serde_json::from_value::<ContentBlock>(value)
                        .map_err(|e| format!("Invalid attachment content: {e}"))?,
                );
            }
        } else if self.flavor.supports_image_prompts(&init) {
            for attachment in attachments.iter().filter(|a| {
                a.kind == ChatAttachmentType::Image
                    && ["image/gif", "image/jpeg", "image/png", "image/webp"]
                        .contains(&a.mime_type.as_str())
            }) {
                let path = resolve(attachment)
                    .ok_or_else(|| format!("Invalid attachment id '{}'", attachment.id))?;
                let bytes = std::fs::read(&path)
                    .map_err(|_| format!("Failed to read attachment '{}'", attachment.id))?;
                use base64::Engine as _;
                let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                blocks.push(ContentBlock::Image(ImageContent::new(
                    data,
                    attachment.mime_type.clone(),
                )));
            }
        }
        if blocks.is_empty() {
            return Err("A turn requires text or supported attachments.".into());
        }
        Ok((blocks, sent_preamble))
    }

    /// Send one `session/prompt` for `turn_id`; its answer settles the turn in the background.
    /// With a gate (P0-01.8: the prompt carries the session's preamble or recalled memory) the
    /// prompt is written only under a permit of it, and this waits for the writer's verdict: a
    /// refused prompt is never written ([PromptNotSent::Refused]) and its answer is never awaited.
    async fn send_prompt(
        self: &Arc<Self>,
        turn_id: String,
        prompt_seq: u64,
        blocks: Vec<ContentBlock>,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<(), PromptNotSent> {
        let failed = |e: &dyn std::fmt::Display| PromptNotSent::Failed(e.to_string());
        let conn = self.conn().map_err(|e| failed(&e))?.clone();
        self.flavor.prompt_sent(&self.session_id());
        let mut request = PromptRequest::new(self.session_id(), blocks);
        if let Some(meta) = meta_of(self.flavor.prompt_meta(&prompt_id_of(&turn_id, prompt_seq))) {
            request = request.meta(meta);
        }
        let message = UntypedMessage::new("session/prompt", request).map_err(|e| failed(&e))?;
        // v1 `watchPromptOutcome` (adapter.ts:6812-6830) starts before the prompt is sent.
        let watch = self
            .flavor
            .watch_prompt_outcome(&self.session_id(), &self.agent_env);
        let prepared = conn.prepare_request(message);
        let gated = gate.map(|gate| {
            let id = serde_json::to_string(prepared.raw_id()).unwrap_or_default();
            let verdict = self.gated.register(id.clone(), gate);
            (id, verdict)
        });
        let mut response = Box::pin(prepared.block_task());
        let mut answered = None;
        if let Some((id, mut verdict)) = gated {
            tokio::select! {
                biased;
                sent = &mut verdict => match sent {
                    Ok(crate::send_gate::Sent::Written) => {}
                    Ok(crate::send_gate::Sent::Refused) => return Err(PromptNotSent::Refused),
                    Ok(crate::send_gate::Sent::WriteFailed) => {
                        return Err(PromptNotSent::Failed(
                            "the session/prompt write to the agent failed".into(),
                        ));
                    }
                    Err(_) => return Err(PromptNotSent::NotWritten),
                },
                // An answer means the prompt was written. A failure before the writer's
                // verdict (the connection closed, or the prompt was never published) counts as
                // written only when the writer already said so; otherwise the prompt is dropped
                // unwritten (the writer never writes a line whose caller stopped waiting).
                answer = &mut response => {
                    if answer.is_err() {
                        self.gated.forget(&id);
                        if let Some(not_sent) = failed_before_verdict(verdict.try_recv()) {
                            return Err(not_sent);
                        }
                    }
                    answered = Some(answer);
                }
            }
        }
        let shared = Arc::clone(self);
        let task_turn_id = turn_id.clone();
        let handle = tokio::spawn(async move {
            let answer = match answered {
                Some(answer) => answer,
                None => response.await,
            };
            match answer {
                Ok(response) => {
                    let failure = match watch {
                        Some(check) => {
                            let seen = response.clone();
                            tokio::task::spawn_blocking(move || check.check(&seen))
                                .await
                                .ok()
                                .flatten()
                        }
                        None => None,
                    };
                    match failure {
                        // A failure the stop reason hid restarts the agent before the next turn.
                        Some(message) => {
                            if shared.settle(&task_turn_id, prompt_seq, Err(message)) {
                                shared.terminate("restart after a failed prompt outcome".into());
                            }
                        }
                        None => {
                            shared
                                .capture_transcript_usage_before_settle(&task_turn_id, prompt_seq)
                                .await;
                            shared.settle(&task_turn_id, prompt_seq, Ok(response));
                        }
                    }
                }
                Err(error) => {
                    let prompt_error = PromptError {
                        code: error.code.into(),
                        message: error.message.clone(),
                        data: error.data.clone(),
                    };
                    if let Some(sign_in_message) = shared.flavor.is_prompt_auth_error(&prompt_error)
                    {
                        shared.auth_required(None, Some(sign_in_message));
                    }
                    // v1 `restartRuntimeAfterPromptError` (adapter.ts:6982-6989).
                    let restart = shared.flavor.restart_after_prompt_error(&prompt_error);
                    if shared.settle(&task_turn_id, prompt_seq, Err(error.to_string())) && restart {
                        shared.terminate("restart after a prompt error".into());
                    }
                }
            }
        });
        let mut state = self.state.lock().expect("state");
        if let Some(turn) = state.turn.as_mut()
            && turn.turn_id == turn_id
            && turn.prompt_seq == prompt_seq
            && let Some(prev) = turn.prompt_abort.replace(handle.abort_handle())
        {
            prev.abort();
        }
        Ok(())
    }

    async fn apply_settings(&self, settings: &TurnSettings) -> Result<(), String> {
        let (mode_changed, first_mode_write, model_changed) = {
            let state = self.state.lock().expect("state");
            (
                state.runtime_mode != Some(settings.runtime_mode.clone()),
                state.runtime_mode.is_none(),
                state.model_selection.as_ref() != Some(&settings.model_selection),
            )
        };
        if mode_changed {
            self.policy.lock().expect("policy").runtime_mode = settings.runtime_mode.clone();
            let (modes, config_options, current_mode, before_full_access) = {
                let state = self.state.lock().expect("state");
                let (_, current) = crate::registry::modes::mode_choices(
                    state.modes.as_ref(),
                    &state.config_options,
                );
                let before = state
                    .full_access_write
                    .as_ref()
                    .filter(|(_, written)| current.as_deref() == Some(written.as_str()))
                    .map(|(before, _)| before.clone());
                (
                    state.modes.clone(),
                    state.config_options.clone(),
                    current,
                    before,
                )
            };
            let context = ModeContext {
                modes: modes.as_ref(),
                config_options: &config_options,
                first_write: first_mode_write,
                before_full_access: before_full_access.as_deref(),
            };
            let written = match self
                .flavor
                .mode_write(settings.runtime_mode.clone(), &context)
            {
                ModeWrite::Keep => None,
                ModeWrite::Unavailable(message) => return Err(message),
                ModeWrite::SetMode(mode_id) => {
                    let request = SetSessionModeRequest::new(self.session_id(), mode_id.clone());
                    self.request(
                        "session/set_mode",
                        json_or_null(&request),
                        self.timeouts.request,
                    )
                    .await
                    .map_err(|e| format!("session/set_mode {mode_id}: {e}"))?;
                    if let Some(modes) = self.state.lock().expect("state").modes.as_mut() {
                        modes.current_mode_id = mode_id.clone();
                    }
                    Some(mode_id)
                }
                ModeWrite::Config(write) => {
                    self.write_config(&write).await?;
                    if let (Some(modes), Some(mode_id)) = (
                        self.state.lock().expect("state").modes.as_mut(),
                        write.value.as_str(),
                    ) {
                        modes.current_mode_id = mode_id.to_owned();
                    }
                    write.value.as_str().map(str::to_owned)
                }
            };
            let mut state = self.state.lock().expect("state");
            state.full_access_write = match (&settings.runtime_mode, current_mode, written) {
                (goat2_contracts::RuntimeMode::FullAccess, Some(before), Some(written))
                    if before != written =>
                {
                    Some((before, written))
                }
                _ => None,
            };
            state.runtime_mode = Some(settings.runtime_mode.clone());
        }
        if model_changed {
            let setup = {
                let state = self.state.lock().expect("state");
                let mut setup = state.setup.clone();
                setup.config_options = state.config_options.clone();
                setup
            };
            let init = self.init.get().cloned().unwrap_or_default();
            let write = self
                .flavor
                .model_write_for(&settings.model_selection, &setup, &init);
            self.apply_model_write(write).await?;
            let mut state = self.state.lock().expect("state");
            // Another model has another window: the agent's last reported size no longer holds
            // until it reports again (the model table answers meanwhile).
            if state
                .model_selection
                .as_ref()
                .is_some_and(|m| m.model != settings.model_selection.model)
            {
                state.context_size = None;
            }
            state.model_selection = Some(settings.model_selection.clone());
        }
        Ok(())
    }

    /// Run one [ModelWrite].
    fn apply_model_write(&self, write: ModelWrite) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            match write {
                ModelWrite::Keep => {}
                ModelWrite::Unavailable { message } => return Err(message),
                ModelWrite::ConfigOption { config_id, value } => {
                    let request = json!({
                        "sessionId": self.session_id(),
                        "configId": config_id,
                        "value": value,
                    });
                    let response = self
                        .request("session/set_config_option", request, self.timeouts.request)
                        .await
                        .map_err(|e| {
                            format!("session/set_config_option {config_id}={value}: {e}")
                        })?;
                    if let Some(options) = response.get("configOptions").and_then(Value::as_array) {
                        self.state.lock().expect("state").config_options = options.clone();
                        if self.probe || self.suppress_instance_notifications {
                            self.flavor.config_options_updated(options);
                        } else {
                            self.flavor.config_options_updated_for_instance(
                                &self.provider_instance_key,
                                options,
                            );
                        }
                    }
                }
                ModelWrite::SetModel { model_id, meta } => {
                    let mut params = json!({"sessionId": self.session_id(), "modelId": model_id});
                    if let Some(meta) = meta {
                        params["_meta"] = Value::Object(meta);
                    }
                    self.request("session/set_model", params, self.timeouts.request)
                        .await
                        .map_err(|e| format!("session/set_model {model_id}: {e}"))?;
                }
                ModelWrite::ConfigOptions(writes) => {
                    for write in &writes {
                        self.write_config(write).await?;
                    }
                }
                ModelWrite::Sequence(writes) => {
                    for write in writes {
                        self.apply_model_write(write).await?;
                    }
                }
                ModelWrite::OrElse(first, second) => {
                    if self.apply_model_write(*first).await.is_err() {
                        self.apply_model_write(*second).await?;
                    }
                }
                ModelWrite::OptionalConfigByCategory { category, value } => {
                    let option = self
                        .state
                        .lock()
                        .expect("state")
                        .config_options
                        .iter()
                        .find(|o| {
                            str_field(o, "type") == Some("select")
                                && str_field(o, "category") == Some(category.as_str())
                        })
                        .cloned();
                    let Some(option) = option else {
                        return Ok(());
                    };
                    let offered = select_values(&option).iter().any(|(v, _)| *v == value);
                    if !offered || str_field(&option, "currentValue") == Some(value.as_str()) {
                        return Ok(());
                    }
                    let Some(config_id) = config_option_id(&option).map(str::to_owned) else {
                        return Ok(());
                    };
                    // A rejected effort is skipped and the agent's default applies.
                    let _ = self
                        .apply_model_write(ModelWrite::ConfigOption { config_id, value })
                        .await;
                }
            }
            Ok(())
        })
    }

    /// v1 runtime `setConfigOption` (AcpSessionRuntime.ts:1023-1075, 1363-1420) and the
    /// `configureSession` option loop's skips (adapter.ts:6076-6113).
    async fn write_config(&self, write: &ConfigWrite) -> Result<(), String> {
        let shown = match &write.value {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let options = self.state.lock().expect("state").config_options.clone();
        let option = options
            .iter()
            .find(|o| crate::wire::config_option_id(o) == Some(write.config_id.as_str()));
        match option {
            None if write.optional => return Ok(()),
            None => {}
            Some(option) => {
                let kind = option.get("type").and_then(Value::as_str);
                if kind == Some("boolean") && !write.value.is_boolean() {
                    if write.optional {
                        return Ok(());
                    }
                    return Err(format!(
                        "Invalid value \"{shown}\" for session config option \"{}\": expected boolean",
                        write.config_id
                    ));
                }
                if kind != Some("boolean") {
                    let Some(value) = write.value.as_str() else {
                        if write.optional {
                            return Ok(());
                        }
                        return Err(format!(
                            "Invalid value {shown} for session config option \"{}\": expected string",
                            write.config_id
                        ));
                    };
                    let allowed: Vec<String> = crate::wire::select_values(option)
                        .into_iter()
                        .map(|(value, _)| value)
                        .collect();
                    if kind == Some("select") && !allowed.iter().any(|a| a == value) {
                        if write.optional {
                            return Ok(());
                        }
                        if !write.allow_unlisted {
                            return Err(format!(
                                "Invalid value \"{value}\" for session config option \"{}\": expected one of {}",
                                write.config_id,
                                allowed.join(", ")
                            ));
                        }
                    }
                }
                if !write.resend_current && option.get("currentValue") == Some(&write.value) {
                    return Ok(());
                }
            }
        }
        let mut request = json!({
            "sessionId": self.session_id(),
            "configId": write.config_id,
            "value": write.value,
        });
        if write.value.is_boolean() {
            request["type"] = json!("boolean");
        }
        match self
            .request("session/set_config_option", request, self.timeouts.request)
            .await
        {
            Ok(response) => {
                if let Some(options) = response.get("configOptions").and_then(Value::as_array) {
                    self.state.lock().expect("state").config_options = options.clone();
                    if self.probe || self.suppress_instance_notifications {
                        self.flavor.config_options_updated(options);
                    } else {
                        self.flavor.config_options_updated_for_instance(
                            &self.provider_instance_key,
                            options,
                        );
                    }
                }
                Ok(())
            }
            Err(error)
                if write.optional
                    && error.code == agent_client_protocol::ErrorCode::INVALID_PARAMS =>
            {
                Ok(())
            }
            Err(error) => Err(format!(
                "session/set_config_option {}={shown}: {error}",
                write.config_id
            )),
        }
    }

    /// v1 an `onStderr` transport error: the open turn fails with `message` and the process ends,
    /// so the next turn starts a fresh one.
    fn fail_process(self: &Arc<Self>, message: String) {
        let current = self
            .state
            .lock()
            .expect("state")
            .turn
            .as_ref()
            .map(|t| (t.turn_id.clone(), t.prompt_seq));
        if let Some((turn_id, seq)) = current {
            self.settle(&turn_id, seq, Err(message.clone()));
        }
        self.terminate(message);
    }

    fn terminate(self: &Arc<Self>, reason: String) {
        self.closing.store(true, Ordering::SeqCst);
        let shared = Arc::clone(self);
        tokio::spawn(async move {
            shared.stop(reason).await;
        });
    }

    async fn wait_teardown(&self) {
        let mut rx = self.teardown_done.subscribe();
        while !*rx.borrow() {
            if rx.changed().await.is_err() {
                break;
            }
        }
    }

    async fn stop(&self, reason: String) {
        if self.stopping.swap(true, Ordering::SeqCst) {
            self.wait_teardown().await;
            return;
        }
        // Take the child BEFORE signalling shutdown_tx so the connection exit task cannot grab
        // the `child` mutex and wait 2 s on `wait_stderr_closed` during an explicit stop.
        let child = self.child.lock().await.take();
        if let Some(bridge) = self.mcp_over_acp.get() {
            bridge.dispose().await;
        }
        if let Some(tx) = self.shutdown_tx.lock().expect("shutdown").take() {
            let _ = tx.send(());
        }
        // v1 adapter.ts:380-382: the session's end ends its client terminals.
        if let Some(terminals) = &self.terminals {
            terminals.dispose_all().await;
        }
        if let Some(mut child) = child {
            let summary = child.shutdown().await;
            if let Some(status) = summary.status {
                let mut exit = self.last_exit.lock().expect("exit");
                if exit.is_none() {
                    *exit = Some(status.to_string());
                }
            }
            let tail = child.stderr_tail();
            if !tail.is_empty() {
                let mut stderr = self.last_stderr.lock().expect("stderr");
                if stderr.is_empty() {
                    *stderr = tail;
                }
            }
        }
        self.on_exit(reason);
        self.teardown_done.send_replace(true);
    }

    /// Hard process-group teardown for wedged cancels and restart-after-interrupt: skips the
    /// stdin-close grace, sends TERM then KILL within 300 ms, reaps the leader, and emits
    /// `EngineEvent::Exited` before returning so the next turn immediately respawns cleanly.
    async fn force_stop(&self, reason: String) {
        if self.stopping.swap(true, Ordering::SeqCst) {
            self.wait_teardown().await;
            return;
        }
        let child = self.child.lock().await.take();
        if let Some(bridge) = self.mcp_over_acp.get() {
            bridge.dispose().await;
        }
        if let Some(tx) = self.shutdown_tx.lock().expect("shutdown").take() {
            let _ = tx.send(());
        }
        if let Some(terminals) = &self.terminals {
            terminals.dispose_all().await;
        }
        if let Some(mut child) = child {
            let summary = child
                .terminate_group_within(Duration::from_millis(300))
                .await;
            if let Some(status) = summary.status {
                let mut exit = self.last_exit.lock().expect("exit");
                if exit.is_none() {
                    *exit = Some(status.to_string());
                }
            }
        }
        self.on_exit(reason);
        self.teardown_done.send_replace(true);
    }

    /// The process or connection ended: fail an open turn, then `Exited` once.
    fn on_exit(&self, reason: String) {
        let _gate = self.wake_gate.lock().expect("wake gate");
        if self.exited.swap(true, Ordering::SeqCst) {
            return;
        }
        let reason = crate::stderr::redact_extra_secrets(&reason, &self.extra_secrets);
        abort_url_auth_waits(&self.url_auth_waits);
        // v1 adapter.ts:380-382: the session scope ends its client terminals on every end, the
        // agent exiting on its own included (review P2: stop alone missed that path).
        if let Some(terminals) = self.terminals.clone() {
            tokio::spawn(async move { terminals.dispose_all().await });
        }
        let mut out = Vec::new();
        {
            let mut guard = self.state.lock().expect("state");
            let state = &mut *guard;
            if let Some(wake) = state.wake.take().filter(|wake| wake.offered) {
                out.push(EngineEvent::ContinuationWithdrawn { key: wake.key });
            }
            let mut open_turn = state.turn.take();
            if let Some(turn) = open_turn.as_mut() {
                state.subagents.release_held_tools(&mut turn.projector);
            }
            state.subagents.exited(&mut out);
            if let Some(mut turn) = open_turn {
                if let Some(abort) = turn.prompt_abort.take() {
                    abort.abort();
                }
                if let Some(timer) = turn.idle_timer.take() {
                    timer.abort();
                }
                if let Some(timer) = turn.transcript_timer.take() {
                    timer.abort();
                }
                turn.background_command_tasks.clear();
                turn.unnamed_background_command_tasks.clear();
                turn.schedule_tool_calls.clear();
                turn.processed_task_kills.clear();
                let status = if turn.interrupted {
                    TurnItemStatus::Interrupted
                } else {
                    TurnItemStatus::Failed
                };
                turn.projector
                    .end_background_tasks_with(BackgroundStatus::Failed, &mut out);
                turn.projector.finish(status, &mut out);
                let _ = turn.settled_tx.send(true);
                out.push(EngineEvent::TurnFinished {
                    turn_id: turn.turn_id.clone(),
                    outcome: if turn.interrupted {
                        TurnOutcome::Interrupted
                    } else {
                        TurnOutcome::Failed {
                            reason: format!("agent exited: {reason}"),
                        }
                    },
                });
            }
            self.cancel_pending(state, &mut out);
        }
        for event in out {
            emit(self, event);
        }
        if let Some(session) = self.session_id.get() {
            self.flavor.release_runtime(session);
        }
        emit(self, EngineEvent::Exited { reason });
    }
}

/// v1 `makeStrictNdJsonRpcParser` (effect-acp strictParser.ts:18-30): the longest stdout line, in
/// characters (v1 counts UTF-16 units; this counts Unicode scalar values).
const MAX_FRAME_CHARS: usize = 16 * 1024 * 1024;

/// A line's bytes are capped at four times [MAX_FRAME_CHARS] while it is read, so memory stays
/// bounded however the bytes decode (final review 7-1 finding 1).
const MAX_FRAME_BYTES: usize = 4 * MAX_FRAME_CHARS;

/// Characters `String::from_utf8_lossy` makes of `bytes`: each valid character, plus one U+FFFD per
/// invalid sequence, as v1's `TextDecoder` output that strictParser counts.
fn lossy_char_count(bytes: &[u8]) -> usize {
    bytes
        .utf8_chunks()
        .map(|chunk| chunk.valid().chars().count() + usize::from(!chunk.invalid().is_empty()))
        .sum()
}

/// Read one stdout line (newline included), at most [MAX_FRAME_CHARS] characters as decoded: a
/// longer line fails the connection (final review finding 5; v1 effect-acp strictParser.ts:17-30
/// decodes, then counts). Invalid UTF-8 is replaced, as v1's `TextDecoder` does, and counts as one
/// character per invalid sequence. None at end of file.
pub(crate) async fn read_frame<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> std::io::Result<Option<String>> {
    let too_big = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "ACP frame exceeds the maximum size",
        )
    };
    let mut line: Vec<u8> = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if line.is_empty() {
                return Ok(None);
            }
            if lossy_char_count(&line) > MAX_FRAME_CHARS {
                return Err(too_big());
            }
            return Ok(Some(String::from_utf8_lossy(&line).into_owned()));
        }
        let newline = available.iter().position(|b| *b == b'\n');
        let take = newline.map_or(available.len(), |i| i + 1);
        if line.len() + take > MAX_FRAME_BYTES + 1 {
            return Err(too_big());
        }
        line.extend_from_slice(&available[..take]);
        reader.consume(take);
        if newline.is_some() {
            if lossy_char_count(&line[..line.len() - 1]) > MAX_FRAME_CHARS {
                return Err(too_big());
            }
            return Ok(Some(String::from_utf8_lossy(&line).into_owned()));
        }
    }
}

/// The id GOAT gives each `session/prompt` of a turn.
pub fn prompt_id_of(turn_id: &str, prompt_seq: u64) -> String {
    format!("{turn_id}:{prompt_seq}")
}

/// A GOAT turn's id: `acp-turn-<sessionId>-<launchNonce>-<counter>`. Item ids, the plan id and
/// prompt ids ([prompt_id_of]) extend it; nothing parses it back, every consumer compares it whole.
fn turn_id_of(session_id: &str, launch_nonce: &str, counter: u64) -> String {
    format!("acp-turn-{session_id}-{launch_nonce}-{counter}")
}

/// 8 random hex characters (32 bits of a v4 UUID): short, carries nothing about the host or user.
fn launch_nonce() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_owned()
}

fn selected(option_id: &str) -> Value {
    json!({"outcome": {"outcome": "selected", "optionId": option_id}})
}

fn cancelled() -> Value {
    json!({"outcome": {"outcome": "cancelled"}})
}

fn is_auth_required(error: &agent_client_protocol::Error) -> bool {
    error.code == agent_client_protocol::ErrorCode::AUTH_REQUIRED
}

/// The schema's `required` ids.
fn required_ids(schema: &Value) -> Vec<String> {
    schema
        .get("required")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// v1 `withOptionalChoices` (elicitationForm.ts:196-220): a single-choice question the schema
/// does not require is optional.
fn with_optional_choices(mut form: NativeElicitationForm, schema: &Value) -> NativeElicitationForm {
    let required = required_ids(schema);
    let properties = schema.get("properties").and_then(Value::as_object);
    for question in &mut form.questions {
        if question.required.is_none()
            && question.multi_select != Some(true)
            && !question.options.is_empty()
            && properties.is_some_and(|p| p.contains_key(&question.id))
            && !required.contains(&question.id)
        {
            question.required = Some(false);
        }
    }
    form
}

/// The session controller handed to the host.
pub struct AcpSession {
    shared: Arc<Shared>,
}

impl AcpSession {
    /// Kill the agent's whole process group now, without the graceful stop (a bounded check ran
    /// out of time while it cleaned up). Needs no `child` lock: the connection's exit path can
    /// hold it while it waits for the agent's stderr to close.
    pub(crate) fn kill_now(&self) {
        if let Some(killer) = self.shared.killer.get() {
            killer.kill();
        }
    }

    /// What `initialize` reported.
    pub fn initialize_info(&self) -> InitializeInfo {
        self.shared.init.get().cloned().unwrap_or_default()
    }

    /// The session setup with the latest config options and modes.
    pub fn session_setup(&self) -> SessionSetup {
        let state = self.shared.state.lock().expect("state");
        let mut setup = state.setup.clone();
        setup.config_options = state.config_options.clone();
        setup.modes = state.modes.clone();
        setup
    }

    /// The latest `available_commands_update` list, if the agent sent one.
    pub fn available_commands(&self) -> Option<Vec<Value>> {
        self.shared
            .state
            .lock()
            .expect("state")
            .available_commands
            .clone()
    }

    /// Wait up to `models_grace` for a model catalog (when setup had none) and up to
    /// `commands_grace` for the command list, concurrently (v1 probe.ts:500-516).
    pub async fn wait_for_advertisements(&self, models_grace: Duration, commands_grace: Duration) {
        fn has_models(shared: &Shared) -> bool {
            let state = shared.state.lock().expect("state");
            state.setup.models.is_some()
                || crate::wire::find_model_config_option(&state.config_options).is_some()
        }
        fn has_commands(shared: &Shared) -> bool {
            shared
                .state
                .lock()
                .expect("state")
                .available_commands
                .is_some()
        }
        async fn until(shared: &Shared, grace: Duration, ready: fn(&Shared) -> bool) {
            let mut rx = shared.advertised.subscribe();
            if ready(shared) {
                return;
            }
            let _ = tokio::time::timeout(grace, async {
                while rx.changed().await.is_ok() {
                    if ready(shared) {
                        return;
                    }
                }
            })
            .await;
        }
        tokio::join!(
            until(&self.shared, models_grace, has_models),
            until(&self.shared, commands_grace, has_commands)
        );
    }

    /// v1 `AcpSessionRuntime.setConfigOption` (AcpSessionRuntime.ts:1023-1075): one config write
    /// as given, without the model-selection rules of [EngineSession::set_config] (model discovery
    /// writes the agent's own values, `default` included, modelDiscovery.ts:33-91).
    pub async fn set_config_option(&self, write: &ConfigWrite) -> Result<(), EngineError> {
        self.shared
            .write_config(write)
            .await
            .map_err(EngineError::Unavailable)
    }

    /// `session/delete` when the agent advertises it (v1 probe.ts:493-498); otherwise nothing.
    pub async fn delete_session(&self, timeout: Duration) -> Result<(), EngineError> {
        let init = self.shared.init.get().cloned().unwrap_or_default();
        if !init.session_delete {
            return Ok(());
        }
        let Some(session_id) = self.shared.session_id.get().cloned() else {
            return Ok(());
        };
        self.shared
            .request(
                "session/delete",
                json!({ "sessionId": session_id }),
                timeout,
            )
            .await
            .map(|_| ())
            .map_err(|e| EngineError::Transport(e.to_string()))
    }

    /// The capabilities negotiated with the started agent (v1 `negotiatedCapabilities`).
    pub fn negotiated_capabilities(&self) -> ProviderCapabilities {
        let init = self.shared.init.get().cloned().unwrap_or_default();
        let state = self.shared.state.lock().expect("state");
        let can_switch = crate::wire::find_model_config_option(&state.config_options).is_some()
            || state.setup.models.is_some();
        crate::capabilities::negotiated_capabilities(
            &self.shared.flavor.capabilities(),
            &init,
            can_switch,
            self.shared.flavor.steers_with_prompt(&init),
        )
    }
}

impl AcpSession {
    /// [EngineSession::start_turn]; P0-01.8: the session/prompt goes through `gate` (the turn's
    /// recalled memory, which also covers the session's policy), or through the session's own
    /// gate when the prompt carries the session's instructions as its preamble. A gated turn is
    /// answered once the writer wrote or refused its prompt: a refusal writes nothing, keeps the
    /// preamble for the next prompt and is Declined(SEND_REFUSED), never retried here.
    async fn start_turn_with(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let shared = &self.shared;
        if shared.exited.load(Ordering::SeqCst) || shared.closing.load(Ordering::SeqCst) {
            return TurnStartResult::Declined {
                reason: "the agent process has ended".into(),
            };
        }
        if shared.state.lock().expect("state").turn.is_some() {
            return TurnStartResult::Declined {
                reason: "a turn is already running".into(),
            };
        }
        if let Err(reason) = shared.apply_settings(settings).await {
            return TurnStartResult::Declined { reason };
        }
        let mut inputs = inputs;
        if let Some(first) = inputs.first_mut() {
            let context = PromptContext {
                cwd: shared.cwd.clone(),
                program: shared.program.clone(),
                launch_env: shared.agent_env.set.clone(),
            };
            first.text = shared
                .flavor
                .rewrite_user_text_for(std::mem::take(&mut first.text), &context)
                .await;
        }
        let preamble = shared.state.lock().expect("state").preamble.clone();
        let (blocks, sent_preamble) = match shared.prompt_blocks(&inputs, preamble.clone()) {
            Ok(prompt) => prompt,
            Err(reason) => return TurnStartResult::Declined { reason },
        };
        let gate = gate.or_else(|| sent_preamble.then(|| shared.session_gate.clone()).flatten());
        let transcript_baseline = if shared.transcript_settlement.is_some() {
            let flavor = Arc::clone(&shared.flavor);
            let session_id = shared.session_id();
            tokio::task::spawn_blocking(move || flavor.session_transcript_baseline(&session_id))
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        let (turn_id, prompt_seq, turn_before) = {
            let mut state = shared.state.lock().expect("state");
            if state.turn.is_some() {
                return TurnStartResult::Declined {
                    reason: "a turn is already running".into(),
                };
            }
            state.turn_counter += 1;
            state.prompt_counter += 1;
            state.stopped_wake_quarantine = false;
            let turn_id = turn_id_of(
                &shared.session_id(),
                &shared.launch_nonce,
                state.turn_counter,
            );
            let (settled_tx, _) = watch::channel(false);
            let projector = TurnProjector::new(
                shared.thread_id.clone(),
                shared.flavor.driver(),
                shared.session_id(),
                turn_id.clone(),
                state.ordinal,
            )
            .with_flavor(Arc::clone(&shared.flavor), shared.agent_env.set.clone());
            let projector = projector.with_redaction(Arc::clone(&shared.tool_redaction));
            let outgoing_prompt = outgoing_v2_prompt(shared.init.get(), &blocks);
            state.turn = Some(ActiveTurn {
                turn_id: turn_id.clone(),
                continuation: false,
                projector,
                prompt_seq: state.prompt_counter,
                interrupted: false,
                settled_tx,
                work_accepted: false,
                prompt_settled: None,
                finalize_generation: 0,
                last_deferred_update: std::time::Instant::now(),
                background_hold_armed: false,
                preserve_runtime: false,
                outgoing_prompt,
                consumed_prompt_message_id: None,
                consumed_prompt_without_id: false,
                schedule_tool_calls: HashSet::new(),
                schedule_settle_ready: false,
                background_command_tasks: HashSet::new(),
                unnamed_background_command_tasks: HashSet::new(),
                processed_task_kills: HashSet::new(),
                background_only_deferral: false,
                idle_generation: 0,
                idle_timer: None,
                transcript_baseline,
                transcript_settle_armed: false,
                transcript_generation: 0,
                transcript_timer: None,
                token_usage_emitted: false,
                pending_token_usage: None,
                prompt_abort: None,
                steered_inputs: Vec::new(),
                permission_decline: None,
            });
            let turn_before = shared.any_turn_started.swap(true, Ordering::SeqCst);
            if sent_preamble {
                state.preamble = None;
            }
            (turn_id, state.prompt_counter, turn_before)
        };
        match shared
            .send_prompt(turn_id.clone(), prompt_seq, blocks, gate)
            .await
        {
            Ok(()) => {
                shared.rearm_idle_settlement();
                shared.rearm_transcript_settlement();
                TurnStartResult::Accepted { turn_id }
            }
            Err(not_sent) => {
                let mut state = shared.state.lock().expect("state");
                if state
                    .turn
                    .as_ref()
                    .is_some_and(|turn| turn.turn_id == turn_id)
                {
                    state.turn = None;
                }
                match not_sent {
                    PromptNotSent::Failed(reason) => TurnStartResult::Unknown { reason },
                    // Nothing reached the agent: the session's preamble still goes in front of
                    // its next prompt, and replay before a first live prompt stays dropped.
                    not_written => {
                        if sent_preamble && state.preamble.is_none() {
                            state.preamble = preamble;
                        }
                        if !turn_before {
                            shared.any_turn_started.store(false, Ordering::SeqCst);
                        }
                        TurnStartResult::Declined {
                            reason: not_written.to_string(),
                        }
                    }
                }
            }
        }
    }
}

#[async_trait]
impl EngineSession for AcpSession {
    fn live_capabilities(&self) -> Option<ProviderCapabilities> {
        self.shared.init.get()?;
        Some(self.negotiated_capabilities())
    }
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.start_turn_with(inputs, settings, None).await
    }

    /// P0-01.8: the session's instructions (session/new, load, resume, or the first prompt's
    /// preamble) and turn prompts go through their gates ([AcpSession::start_turn_with]).
    fn send_gate_support(&self) -> bool {
        true
    }

    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        self.start_turn_with(inputs, settings, gate).await
    }

    /// P0-01.8: an ACP continuation writes nothing to the agent (it replays a wake the agent
    /// already ran on its own, [EngineSession::start_continuation] below), and the host appends
    /// no recall to one, so there is no write to gate.
    async fn start_continuation_gated(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let _ = gate;
        self.start_continuation(key, inputs, settings).await
    }

    async fn start_continuation(
        &self,
        key: &str,
        _inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        let shared = &self.shared;
        let _gate = shared.wake_gate.lock().expect("wake gate");
        let (turn_id, wake) = {
            let mut state = shared.state.lock().expect("state");
            if shared.exited.load(Ordering::SeqCst)
                || shared.closing.load(Ordering::SeqCst)
                || state.turn.is_some()
                || state
                    .wake
                    .as_ref()
                    .is_none_or(|w| w.key != key || !w.offered)
            {
                return TurnStartResult::Declined {
                    reason: "continuation no longer available".into(),
                };
            }
            let wake = state.wake.take().expect("wake");
            state.turn_counter += 1;
            state.prompt_counter += 1;
            let turn_id = turn_id_of(
                &shared.session_id(),
                &shared.launch_nonce,
                state.turn_counter,
            );
            let (settled_tx, _) = watch::channel(false);
            let projector = TurnProjector::new(
                shared.thread_id.clone(),
                shared.flavor.driver(),
                shared.session_id(),
                turn_id.clone(),
                state.ordinal,
            )
            .with_flavor(Arc::clone(&shared.flavor), shared.agent_env.set.clone());
            let projector = projector.with_redaction(Arc::clone(&shared.tool_redaction));
            let outgoing_prompt = None;
            state.turn = Some(ActiveTurn {
                turn_id: turn_id.clone(),
                continuation: true,
                projector,
                prompt_seq: state.prompt_counter,
                interrupted: false,
                settled_tx,
                work_accepted: false,
                prompt_settled: Some(Ok(json!({"stopReason": "end_turn"}))),
                finalize_generation: 0,
                last_deferred_update: std::time::Instant::now(),
                background_hold_armed: false,
                preserve_runtime: false,
                outgoing_prompt,
                consumed_prompt_message_id: None,
                consumed_prompt_without_id: false,
                schedule_tool_calls: HashSet::new(),
                schedule_settle_ready: false,
                background_command_tasks: HashSet::new(),
                unnamed_background_command_tasks: HashSet::new(),
                processed_task_kills: HashSet::new(),
                background_only_deferral: false,
                idle_generation: 0,
                idle_timer: None,
                transcript_baseline: None,
                transcript_settle_armed: false,
                transcript_generation: 0,
                transcript_timer: None,
                token_usage_emitted: false,
                pending_token_usage: None,
                prompt_abort: None,
                steered_inputs: Vec::new(),
                permission_decline: None,
            });
            (turn_id, wake)
        };
        if let Some(run_id) = settings.run_id.clone() {
            emit(
                shared,
                EngineEvent::TurnStarted {
                    run_id,
                    turn: goat2_contracts::EngineTurnRef {
                        driver: shared.flavor.engine_driver(),
                        id: turn_id.clone(),
                    },
                },
            );
        }
        for frame in wake.buffer.into_frames() {
            shared.on_session_update_inner(&frame, true);
        }
        shared.rearm_deferred_finalize();
        TurnStartResult::Accepted { turn_id }
    }

    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        let shared = &self.shared;
        let init = shared.init.get().cloned().unwrap_or_default();
        if !shared.flavor.steers_with_prompt(&init) {
            // ACP steers by interrupt and restart (capabilities.ts:39); the host does that.
            return SteerResult::Declined {
                reason: "this agent takes a new message only between turns".into(),
            };
        }
        let blocks = match shared.prompt_blocks(&inputs, None) {
            Ok((blocks, _)) => blocks,
            Err(reason) => return SteerResult::Declined { reason },
        };
        let transcript_baseline = if shared.transcript_settlement.is_some() {
            let flavor = Arc::clone(&shared.flavor);
            let session_id = shared.session_id();
            tokio::task::spawn_blocking(move || flavor.session_transcript_baseline(&session_id))
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        let steer_ids: Vec<InputId> = inputs.iter().map(|i| i.input_id.clone()).collect();
        let prompt_seq = {
            let mut state = shared.state.lock().expect("state");
            state.prompt_counter += 1;
            let next = state.prompt_counter;
            match state.turn.as_mut() {
                // A prompt already answered and waiting to finish (deferred finalize) takes no steer:
                // its next prompt's answer would be ignored (final review 7-1 finding 4).
                Some(turn) if turn.turn_id == turn_id && turn.prompt_settled.is_some() => {
                    return SteerResult::Declined {
                        reason: format!("turn {turn_id} is finishing"),
                    };
                }
                Some(turn) if turn.turn_id == turn_id && !turn.interrupted => {
                    turn.prompt_seq = next;
                    turn.steered_inputs.extend(steer_ids.iter().cloned());
                    turn.permission_decline = None;
                    turn.set_outgoing_prompt(outgoing_v2_prompt(shared.init.get(), &blocks));
                    turn.schedule_settle_ready = false;
                    turn.idle_generation += 1;
                    if let Some(timer) = turn.idle_timer.take() {
                        timer.abort();
                    }
                    turn.transcript_baseline = transcript_baseline;
                    turn.transcript_settle_armed = false;
                    turn.transcript_generation += 1;
                    if let Some(timer) = turn.transcript_timer.take() {
                        timer.abort();
                    }
                    next
                }
                Some(_) => {
                    return SteerResult::RefusedUnowned {
                        reason: format!("turn {turn_id} is not the running turn"),
                    };
                }
                None => {
                    return SteerResult::Declined {
                        reason: format!("turn {turn_id} ended before it could be steered"),
                    };
                }
            }
        };
        // P0-01.8: a steer carries no GOAT memory (no preamble, and the host appends recall
        // only to a turn start's input), so it is written ungated.
        match shared
            .send_prompt(turn_id.to_owned(), prompt_seq, blocks, None)
            .await
        {
            Ok(()) => {
                shared.rearm_idle_settlement();
                shared.rearm_transcript_settlement();
                SteerResult::Accepted
            }
            Err(not_sent) => {
                let mut state = shared.state.lock().expect("state");
                if let Some(turn) = state.turn.as_mut()
                    && turn.turn_id == turn_id
                {
                    turn.steered_inputs.retain(|id| !steer_ids.contains(id));
                }
                SteerResult::Unknown {
                    reason: not_sent.to_string(),
                }
            }
        }
    }

    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        let shared = &self.shared;
        {
            let mut state = shared.state.lock().expect("state");
            if state
                .turn
                .as_ref()
                .is_some_and(|turn| turn.turn_id == turn_id)
            {
                state.stopped_wake_quarantine = true;
                if let Some(wake) = state.wake.take().filter(|wake| wake.offered) {
                    emit(shared, EngineEvent::ContinuationWithdrawn { key: wake.key });
                }
            }
        }
        // v1 adapter.ts:7874-8082: the prompt already answered and the turn waits for background
        // work. There is no prompt to cancel, so the turn ends here; with
        // `preserveRuntimeOnSettledInterrupt` the agent is neither cancelled nor restarted and its
        // MCP calls keep running (`stopMcpCalls: !settledSoftInterrupt`), so its background work
        // goes on.
        let settled = {
            let mut out = Vec::new();
            let settled = {
                let mut state = shared.state.lock().expect("state");
                let settled = match state.turn.as_mut() {
                    Some(turn) if turn.turn_id == turn_id && turn.prompt_settled.is_some() => {
                        turn.interrupted = true;
                        turn.idle_generation += 1;
                        if let Some(timer) = turn.idle_timer.take() {
                            timer.abort();
                        }
                        turn.transcript_generation += 1;
                        if let Some(timer) = turn.transcript_timer.take() {
                            timer.abort();
                        }
                        turn.preserve_runtime =
                            shared.flavor.preserve_runtime_on_settled_interrupt();
                        let preserve = turn.preserve_runtime;
                        if !preserve {
                            turn.background_command_tasks.clear();
                            turn.unnamed_background_command_tasks.clear();
                            turn.schedule_tool_calls.clear();
                            turn.processed_task_kills.clear();
                            turn.projector.clear_background_tracking();
                        }
                        Some((turn.prompt_seq, turn.prompt_settled.clone(), preserve))
                    }
                    _ => None,
                };
                if let Some((_, _, preserve)) = &settled {
                    shared.cancel_pending(&mut state, &mut out);
                    if !*preserve {
                        // T3Code #49409: settled-turn Stop clears carryover subagents and
                        // in-flight MCP calls when the runtime is not preserved.
                        state.subagents.interrupt_all(&mut out);
                        if let Some(bridge) = shared.mcp_over_acp.get() {
                            bridge.stop_calls();
                        }
                    }
                }
                settled
            };
            for event in out {
                emit(shared, event);
            }
            settled
        };
        if let Some((prompt_seq, Some(result), preserve)) = settled {
            if !preserve {
                let mut cancel = CancelNotification::new(shared.session_id());
                if let Some(meta) = meta_of(shared.flavor.cancel_meta()) {
                    cancel = cancel.meta(meta);
                }
                let _ = shared.notify("session/cancel", json_or_null(&cancel));
            }
            shared.finalize(turn_id, prompt_seq, result);
            if !preserve
                && shared.flavor.restart_after_interrupt()
                && !shared.exited.load(Ordering::SeqCst)
            {
                shared.force_stop("restart after interrupt".into()).await;
            }
            return Ok(());
        }
        let mut settled_rx = {
            let mut out = Vec::new();
            let rx = {
                let mut state = shared.state.lock().expect("state");
                let Some(turn) = state.turn.as_mut() else {
                    return Ok(());
                };
                if turn.turn_id != turn_id {
                    return Ok(());
                }
                turn.interrupted = true;
                turn.idle_generation += 1;
                if let Some(timer) = turn.idle_timer.take() {
                    timer.abort();
                }
                turn.transcript_generation += 1;
                if let Some(timer) = turn.transcript_timer.take() {
                    timer.abort();
                }
                let rx = turn.settled_tx.subscribe();
                shared.cancel_pending(&mut state, &mut out);
                // v1 cancelPendingRuntimeRequests: MCP calls the agent made over ACP stop too.
                if let Some(bridge) = shared.mcp_over_acp.get() {
                    bridge.stop_calls();
                }
                rx
            };
            for event in out {
                emit(shared, event);
            }
            rx
        };
        let mut cancel = CancelNotification::new(shared.session_id());
        if let Some(meta) = meta_of(shared.flavor.cancel_meta()) {
            cancel = cancel.meta(meta);
        }
        let notify_ok = shared
            .notify("session/cancel", json_or_null(&cancel))
            .is_ok();
        if shared.flavor.settles_prompt_on_cancel() {
            let prompt_seq = shared
                .state
                .lock()
                .expect("state")
                .turn
                .as_ref()
                .filter(|t| t.turn_id == turn_id)
                .map(|t| t.prompt_seq);
            if let Some(seq) = prompt_seq {
                shared.settle(turn_id, seq, Ok(json!({"stopReason": "cancelled"})));
            }
        }
        let cancel_timeout = match shared.flavor.cancel_grace() {
            Some(grace) => shared.timeouts.cancel.min(grace),
            None => shared.timeouts.cancel,
        };
        let settled_within_grace = if notify_ok {
            tokio::time::timeout(cancel_timeout, async {
                while !*settled_rx.borrow() {
                    if settled_rx.changed().await.is_err() {
                        break;
                    }
                }
            })
            .await
            .is_ok()
        } else {
            false
        };
        if !settled_within_grace {
            // The agent did not settle its prompt within the bounded cancel grace (or its
            // transport is already broken): abort the local prompt task immediately, finalize
            // the turn deterministically as Interrupted, and hard-terminate + reap the wedged
            // process group before returning so the next turn respawns a clean session.
            let prompt_seq = {
                let mut state = shared.state.lock().expect("state");
                if let Some(turn) = state.turn.as_mut().filter(|t| t.turn_id == turn_id) {
                    if let Some(abort) = turn.prompt_abort.take() {
                        abort.abort();
                    }
                    Some(turn.prompt_seq)
                } else {
                    None
                }
            };
            if let Some(seq) = prompt_seq {
                shared.settle(turn_id, seq, Err("cancel timed out".into()));
            }
            shared
                .force_stop("the agent did not stop after session/cancel".into())
                .await;
        } else if shared.flavor.restart_after_interrupt() && !shared.exited.load(Ordering::SeqCst) {
            shared.force_stop("restart after interrupt".into()).await;
        }
        Ok(())
    }

    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        let pending = self
            .shared
            .state
            .lock()
            .expect("state")
            .pending
            .remove(key)
            .ok_or_else(|| EngineError::Unavailable(format!("no open request {key}")))?;
        match pending {
            Pending::Permission {
                responder,
                options,
                identity,
                suppress_session,
                execute_turn,
            } => {
                let choice = match answer.outcome {
                    RequestOutcome::Accept => Some(PermissionChoice::Accept),
                    RequestOutcome::AcceptForSession | RequestOutcome::AcceptAlways => {
                        if suppress_session {
                            Some(PermissionChoice::Accept)
                        } else {
                            Some(PermissionChoice::AcceptForSession)
                        }
                    }
                    RequestOutcome::Decline => Some(PermissionChoice::Decline),
                    _ => None,
                };
                // P2-B: updates that arrived while the approval waited may name another tool; the
                // person approved the tool shown, so an accept then becomes a refusal.
                // A record that existed when the approval was raised and is gone now cannot be
                // checked, so it counts as changed (review P3).
                let changed = identity.as_ref().is_some_and(|shown| {
                    match self
                        .shared
                        .state
                        .lock()
                        .expect("state")
                        .call_records
                        .view(&shown.session, &shown.identity.call_id)
                    {
                        Some(record) => record.contradicts(&shown.identity),
                        None => shown.recorded,
                    }
                });
                if changed
                    && matches!(
                        choice,
                        Some(PermissionChoice::Accept | PermissionChoice::AcceptForSession)
                    )
                {
                    self.shared.refuse_permission(
                        "the tool call changed after the approval was shown",
                        &options,
                        responder,
                    );
                    self.shared.rearm_idle_settlement();
                    self.shared.rearm_transcript_settlement();
                    return Ok(());
                }
                let option =
                    choice.and_then(|c| self.shared.flavor.permission_option_id(&options, c));
                if suppress_session && choice == Some(PermissionChoice::Accept) && option.is_none()
                {
                    self.shared.refuse_permission(
                        "this tool cannot be allowed for the session and the agent offered no allow-once option",
                        &options,
                        responder,
                    );
                    self.shared.rearm_idle_settlement();
                    self.shared.rearm_transcript_settlement();
                    return Ok(());
                }
                // v1 makeAcpClientPolicyGrants (clientPolicy.ts:357-373): an accepted execute
                // approval opens client terminals for its turn, or for the session.
                if let (Some(turn), Some(_)) = (&execute_turn, &option) {
                    let mut grants = self.shared.execute_grants.lock().expect("grants");
                    match choice {
                        Some(PermissionChoice::AcceptForSession) => grants.session = true,
                        Some(PermissionChoice::Accept) => grants.turn = Some(turn.clone()),
                        _ => {}
                    }
                }
                if matches!(
                    answer.outcome,
                    RequestOutcome::Decline | RequestOutcome::Cancel
                ) {
                    if let Some(turn) = self.shared.state.lock().expect("state").turn.as_mut() {
                        turn.record_permission_decline(None);
                    }
                } else if matches!(
                    answer.outcome,
                    RequestOutcome::Accept
                        | RequestOutcome::AcceptForSession
                        | RequestOutcome::AcceptAlways
                ) && let Some(turn) =
                    self.shared.state.lock().expect("state").turn.as_mut()
                {
                    turn.permission_decline = None;
                }
                let response = option.map(|id| selected(&id)).unwrap_or_else(cancelled);
                responder
                    .respond(response)
                    .map_err(|e| EngineError::Transport(e.to_string()))?;
            }
            Pending::Elicitation {
                responder,
                form,
                nested,
            } => {
                let response = match (answer.outcome, form) {
                    (
                        RequestOutcome::Answered | RequestOutcome::Accept,
                        Some(QuestionForm::Parsed(form)),
                    ) => {
                        let answers = answer.answers.unwrap_or_default();
                        match form.content(&answers) {
                            Some(content) => json!({"action": "accept", "content": content}),
                            None => json!({"action": "cancel"}),
                        }
                    }
                    (
                        RequestOutcome::Answered | RequestOutcome::Accept,
                        Some(QuestionForm::Native(form, required)),
                    ) => {
                        let answers = answer.answers.unwrap_or_default();
                        // v1 withOptionalChoices: a required question left unanswered cancels.
                        if form
                            .questions
                            .iter()
                            .any(|q| required.contains(&q.id) && !answers.contains_key(&q.id))
                        {
                            json!({"action": "cancel"})
                        } else {
                            (form.respond)(&answers)
                        }
                    }
                    (RequestOutcome::Answered | RequestOutcome::Accept, None) => {
                        json!({"action": "accept"})
                    }
                    (RequestOutcome::Decline, _) => json!({"action": "decline"}),
                    _ => json!({"action": "cancel"}),
                };
                responder
                    .respond(if nested {
                        json!({ "action": response })
                    } else {
                        response
                    })
                    .map_err(|e| EngineError::Transport(e.to_string()))?;
            }
            Pending::ExtQuestion {
                responder,
                answer: build,
            } => {
                let reply = match answer.outcome {
                    RequestOutcome::Answered | RequestOutcome::Accept => {
                        build(Some(&answer.answers.unwrap_or_default()))
                    }
                    _ => build(None),
                };
                responder
                    .respond(reply)
                    .map_err(|e| EngineError::Transport(e.to_string()))?;
            }
        }
        self.shared.rearm_idle_settlement();
        self.shared.rearm_transcript_settlement();
        Ok(())
    }

    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        self.shared
            .apply_settings(settings)
            .await
            .map_err(EngineError::Unavailable)
    }

    fn group_rss_bytes(&self) -> Option<u64> {
        let pgid = self.shared.pgid.get().copied()?;
        crate::process::group_rss_bytes_of(pgid as u32).ok()
    }

    fn uses_os_group_rss(&self) -> bool {
        cfg!(unix)
    }

    fn process_group_id(&self) -> Option<i32> {
        self.shared.pgid.get().copied()
    }

    /// G25 2C: the child session comes from this session's own subagent state (never from a
    /// stored item); the flavor reads its transcript off the runtime, outside the state lock.
    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<goat2_engine_api::SubagentDetail>, EngineError> {
        let redaction = Arc::clone(&self.shared.tool_redaction);
        let (child, live_fallback) = {
            let state = self.shared.state.lock().expect("state");
            let child = state.subagents.child_session_of_item(item_id);
            let fallback = state
                .subagents
                .detail_for_item(item_id, &|text| redaction.replace_all(text));
            (child, fallback)
        };
        if let Some(child) = child {
            let flavor = Arc::clone(&self.shared.flavor);
            let scrub_redaction = Arc::clone(&redaction);
            // The session's own GOAT MCP token and home, as on the parent's tool rows, replaced in
            // every text before it is cut (review P1: the shared ruleset alone misses a bare token).
            let transcript = tokio::task::spawn_blocking(move || {
                flavor.subagent_transcript(&child, &|text| scrub_redaction.replace_all(text))
            })
            .await
            .ok()
            .flatten();
            if let Some(transcript) = transcript {
                return Ok(Some(goat2_engine_api::SubagentDetail {
                    activity: transcript.activity(),
                    result: transcript.final_response.clone(),
                    model: transcript.model.clone(),
                    duration_ms: transcript.duration_ms,
                }));
            }
        }
        Ok(live_fallback)
    }

    fn program_status(&self) -> goat2_engine_api::ProgramStatus {
        self.shared
            .program_status_check
            .as_ref()
            .map_or(goat2_engine_api::ProgramStatus::Unknown, |check| check())
    }

    fn is_exited(&self) -> bool {
        self.shared.exited.load(Ordering::SeqCst) || self.shared.closing.load(Ordering::SeqCst)
    }

    async fn shutdown(&self) {
        self.shared.stop("shutdown".into()).await;
    }
}

/// Grok tool-search discovery hint alone (used when `$GOAT_ACP_MCP_CALL` is not configured).
const GOAT_ACP_SEARCH_TOOL_HINT: &str =
    "With tool search (Grok), `search_tool` finds `goat_describe` and `goat_call`.";

/// v1 `GOAT_ACP_TOOL_FALLBACK` (`packages/provider-core/src/server/orchestrationInstructions.ts:59-60`),
/// adapted for GOAT 2's native `goat2-acp-mcp-bridge` CLI (`$GOAT_ACP_MCP_CALL`).
pub const GOAT_ACP_TOOL_FALLBACK: &str = "With tool search (Grok), `search_tool` finds `goat_describe` and `goat_call`. Without GOAT tools, run `\"$GOAT_ACP_MCP_CALL\" acp-mcp-call <path> '<json>'`; in Windows PowerShell, `'{}' | & $env:GOAT_ACP_MCP_CALL acp-mcp-call <path> -` with non-ASCII as `\\uXXXX`.";

fn has_acp_tool_fallback_hint(text: &str) -> bool {
    text.contains("acp-mcp-call") || text.contains("search_tool")
}

fn references_goat_orchestration(text: &str) -> bool {
    text.contains("## GOAT orchestration") || text.contains("goat_describe")
}

/// Append [GOAT_ACP_TOOL_FALLBACK] (or [GOAT_ACP_SEARCH_TOOL_HINT] when `$GOAT_ACP_MCP_CALL` is
/// unavailable) to ACP instructions when GOAT MCP is active and the session carries GOAT
/// orchestration instructions without already naming the fallback.
fn with_acp_tool_fallback(
    append: Option<String>,
    preamble: Option<String>,
    has_mcp: bool,
    has_bridge_call: bool,
) -> (Option<String>, Option<String>) {
    if !has_mcp {
        return (append, preamble);
    }
    let already_present = append.as_deref().is_some_and(has_acp_tool_fallback_hint)
        || preamble.as_deref().is_some_and(has_acp_tool_fallback_hint);
    if already_present {
        return (append, preamble);
    }
    let hint = if has_bridge_call {
        GOAT_ACP_TOOL_FALLBACK
    } else {
        GOAT_ACP_SEARCH_TOOL_HINT
    };
    if let Some(text) = append {
        if references_goat_orchestration(&text) {
            return (Some(format!("{text}\n\n{hint}")), preamble);
        }
        return (Some(text), preamble);
    }
    if let Some(text) = preamble {
        if references_goat_orchestration(&text) {
            return (None, Some(format!("{text}\n\n{hint}")));
        }
        return (None, Some(text));
    }
    (None, None)
}

/// Collect deduplicated, existing read-only skill directories from `SessionSkills` for ACP
/// client filesystem reads (`fs/read_text_file`).
///
/// Includes `skills.skill_dirs` in order, plus parent directories of materialized built-in skill
/// files (`screen_code_skill_path`, `browser_skill_path`, `computer_use_skill_path`) when not
/// already covered by an earlier root.
fn collect_skill_read_roots(skills: &goat2_engine_api::SessionSkills) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut canonical_roots: Vec<PathBuf> = Vec::new();
    let mut push_dir = |dir: &std::path::Path, skip_if_covered: bool| {
        if dir.as_os_str().is_empty() || !dir.is_dir() {
            return;
        }
        let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let duplicate = if skip_if_covered {
            canonical_roots
                .iter()
                .any(|existing| canonical == *existing || canonical.starts_with(existing))
        } else {
            canonical_roots.contains(&canonical)
        };
        if !duplicate {
            roots.push(dir.to_path_buf());
            canonical_roots.push(canonical);
        }
    };
    for dir in &skills.skill_dirs {
        push_dir(dir, false);
    }
    for path in [
        skills.screen_code_skill_path.as_deref(),
        skills.browser_skill_path.as_deref(),
        skills.computer_use_skill_path.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(parent) = path.parent() {
            push_dir(parent, true);
        }
    }
    roots
}

/// Merge per-session readable attachment files with immutable read-only skill roots for
/// `fs/read_text_file`.
fn readable_roots_for_client_read(
    attachments: &[PathBuf],
    skill_read_roots: &[PathBuf],
) -> Vec<PathBuf> {
    let mut roots = Vec::with_capacity(attachments.len() + skill_read_roots.len());
    roots.extend(attachments.iter().cloned());
    roots.extend(skill_read_roots.iter().cloned());
    roots
}

/// Merge the flavor's command with the host's `SessionSpec.launch` overrides.
pub(crate) fn launch_for(
    flavor: &dyn AcpFlavor,
    spec: &SessionSpec,
) -> Result<Launch, EngineError> {
    let mut command = flavor.launch(spec)?;
    for (name, value) in spec.skills.safe_env() {
        command.env.retain(|(n, _)| n != &name);
        command.env.push((name, value));
    }
    if let Some(over) = spec.launch() {
        if let Some(binary) = &over.binary {
            command.program = binary.clone();
        }
        if !over.args.is_empty() {
            command.args = over.args.clone();
        }
        for (name, value) in &over.env {
            command.env.retain(|(n, _)| n != name);
            command.env.push((name.clone(), value.clone()));
        }
    }
    flavor.finish_launch_for(spec, &mut command)?;
    let mut launch = Launch::new(command.program).without_host_identity();
    launch.args = command.args.into_iter().map(Into::into).collect();
    launch.cwd = Some(PathBuf::from(&spec.engine.cwd));
    launch.remove_env(command.env_remove);
    launch.env_set = command
        .env
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
    Ok(launch)
}

#[cfg(test)]
fn handshake_error(
    step: &str,
    error: agent_client_protocol::Error,
    stderr: &str,
    extra_secrets: &[String],
) -> EngineError {
    handshake_error_with_exit(step, error, stderr, None, extra_secrets)
}

/// T3Code #48917: when the child process exits before `step` (`initialize`, `authenticate`,
/// `session setup`) completes, surface the process exit status explicitly alongside the last
/// stderr lines instead of a generic transport EOF/interrupt error.
fn handshake_error_with_exit(
    step: &str,
    error: agent_client_protocol::Error,
    stderr: &str,
    exit_status: Option<&str>,
    extra_secrets: &[String],
) -> EngineError {
    let tail: String = stderr
        .lines()
        .rev()
        .take(5)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n");
    let head = match exit_status.map(str::trim).filter(|s| !s.is_empty()) {
        Some(status) => format!("{step}: agent exited before {step} completed ({status}): {error}"),
        None => format!("{step}: {error}"),
    };
    let raw = if tail.is_empty() {
        head
    } else {
        format!("{head}\n{tail}")
    };
    EngineError::StartFailed(crate::stderr::redact_extra_secrets(&raw, extra_secrets))
}

/// P0-01.8: a start whose instructions the send gate refused; nothing with them was written.
fn refused() -> EngineError {
    EngineError::NotAllowed(SEND_REFUSED_MEMORY_WITHDRAWN.into())
}

fn is_refusal(error: &EngineError) -> bool {
    matches!(error, EngineError::NotAllowed(reason) if is_send_refused(reason))
}

/// A failed start, with the initialize result when the agent got that far.
pub(crate) struct StartFailure {
    pub error: EngineError,
    pub init: Option<InitializeInfo>,
    /// What the agent emitted before failing (sign-in URLs); None when it never started.
    pub events: Option<mpsc::UnboundedReceiver<EngineEvent>>,
    /// True when the failure was a transient transport/process/stale-lock error eligible for a
    /// bounded retry on flavors that opt in (e.g. Antigravity). Never true for auth-required,
    /// invalid configuration, unsupported protocol, or version refusals.
    pub retryable: bool,
}

impl StartFailure {
    fn new(
        error: EngineError,
        init: Option<InitializeInfo>,
        events: mpsc::UnboundedReceiver<EngineEvent>,
    ) -> Self {
        Self {
            error,
            init,
            events: Some(events),
            retryable: false,
        }
    }

    fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }
}

impl From<EngineError> for StartFailure {
    fn from(error: EngineError) -> Self {
        Self {
            error,
            init: None,
            events: None,
            retryable: false,
        }
    }
}

struct HandshakeFailure {
    error: EngineError,
    retryable: bool,
}

impl HandshakeFailure {
    fn permanent(error: EngineError) -> Self {
        Self {
            error,
            retryable: false,
        }
    }

    fn transient(error: EngineError) -> Self {
        Self {
            error,
            retryable: true,
        }
    }
}

impl From<EngineError> for HandshakeFailure {
    fn from(error: EngineError) -> Self {
        Self::permanent(error)
    }
}

/// True when a `session/update` notification explicitly marks itself as historical replay
/// (`_meta.isReplay: true`, `update._meta.isReplay: true`, or `update.isReplay: true`).
fn session_update_is_replay(params: &Value) -> bool {
    let is_true = |v: Option<&Value>| v == Some(&Value::Bool(true));
    if is_true(params.get("_meta").and_then(|m| m.get("isReplay"))) {
        return true;
    }
    if let Some(update) = params.get("update")
        && (is_true(update.get("isReplay"))
            || is_true(update.get("_meta").and_then(|m| m.get("isReplay"))))
    {
        return true;
    }
    false
}

/// Startup metadata updates that legitimately arrive before the first `session/prompt` turn
/// or while `session/load` is in flight. Everything else before the first turn or while
/// `session/load` is in flight is historical replay and must be dropped.
fn is_startup_metadata_update(params: &Value) -> bool {
    matches!(
        params
            .get("update")
            .and_then(|u| u.get("sessionUpdate"))
            .and_then(Value::as_str),
        Some(
            "current_mode_update"
                | "config_option_update"
                | "available_commands_update"
                | "usage_update"
                | "session_info_update"
        )
    )
}

/// True when a `session/update` notification must be suppressed: always for explicit replay
/// frames, and for non-metadata updates while `session/load` is in flight or before the first
/// live turn starts.
fn should_drop_session_update(params: &Value, pre_turn: bool) -> bool {
    session_update_is_replay(params) || (pre_turn && !is_startup_metadata_update(params))
}

struct LoadingSessionGuard<'a> {
    flag: &'a AtomicBool,
}

impl<'a> LoadingSessionGuard<'a> {
    fn enter(flag: &'a AtomicBool) -> Self {
        flag.store(true, Ordering::SeqCst);
        Self { flag }
    }
}

impl Drop for LoadingSessionGuard<'_> {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::SeqCst);
    }
}

/// True when a `session/resume` or `session/load` error indicates the persisted session id is
/// stale or missing (e.g. after a hard process kill or account re-login), so opening a fresh
/// session can recover cleanly instead of trapping the thread. Requires session-specific wording
/// so missing models, files, or credentials are never misclassified as a stale session.
fn is_stale_session_error(error: &agent_client_protocol::Error) -> bool {
    if is_auth_required(error) || error.code == agent_client_protocol::ErrorCode::METHOD_NOT_FOUND {
        return false;
    }
    let msg = error.message.to_ascii_lowercase();
    msg.contains("session not found")
        || msg.contains("no such session")
        || msg.contains("unknown session")
        || msg.contains("invalid session")
        || msg.contains("session expired")
        || msg.contains("session does not exist")
        || (msg.contains("session")
            && (msg.contains("not found") || msg.contains("does not exist")))
}

/// How a probe's start failure names an agent that wants a sign-in.
pub(crate) const AUTH_REQUIRED_PREFIX: &str = "authentication required";

/// The sign-in links a failed start sent (session-scoped `AuthRequired` with a URL), in order.
/// Link-less sign-in notices are left out: the host would let one replace the link.
fn signin_links(events: Option<mpsc::UnboundedReceiver<EngineEvent>>) -> Vec<EngineEvent> {
    let Some(mut events) = events else {
        return Vec::new();
    };
    let mut links = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let EngineEvent::AuthRequired {
            url: Some(url),
            message,
            ..
        } = event
        {
            // The agent that asked is gone, so there is nothing to answer.
            links.push(EngineEvent::AuthRequired {
                turn_id: None,
                url: Some(url),
                message,
                key: None,
            });
        }
    }
    links
}

/// A start that failed after the agent sent the person a sign-in link (final review finding 7).
/// v1 hands such a link to the provider's runtime coordinator, which outlives the failed start
/// (registry adapter.ts:425-436; the probe keeps it too, probe.ts:461-487). GOAT 2 hands it to
/// the host as a session-scoped `AuthRequired` on this handle, so it stays until the person
/// resolves it or the session stops. The turn that caused the start is declined with the start
/// error; a later turn starts the agent again and then runs on it.
struct SigninPending {
    factory: AcpEngineFactory,
    spec: SessionSpec,
    /// P0-01.8: the session's gate ([EngineFactory::start_gated]), for the later start.
    session_gate: Option<Arc<dyn SendGate>>,
    events: mpsc::UnboundedSender<EngineEvent>,
    /// The start error, answered to the first turn.
    error: Mutex<Option<String>>,
    /// The agent once a later start worked.
    live: Mutex<Option<Arc<AcpSession>>>,
    stopped: AtomicBool,
    /// One start at a time.
    starting: tokio::sync::Mutex<()>,
}

impl SigninPending {
    fn handle(
        factory: AcpEngineFactory,
        spec: SessionSpec,
        session_gate: Option<Arc<dyn SendGate>>,
        error: EngineError,
        links: Vec<EngineEvent>,
    ) -> EngineHandle {
        let (events, rx) = mpsc::unbounded_channel();
        for link in links {
            let _ = events.send(link);
        }
        // A resumable session stays the card's pointer; without one there is none yet.
        let engine_ref = spec.resume.clone().unwrap_or_else(|| EngineRef {
            driver: factory.flavor.engine_driver(),
            id: String::new(),
        });
        EngineHandle {
            session: Box::new(Self {
                factory,
                spec,
                session_gate,
                events,
                error: Mutex::new(Some(error.to_string())),
                live: Mutex::new(None),
                stopped: AtomicBool::new(false),
                starting: tokio::sync::Mutex::new(()),
            }),
            events: rx,
            engine_ref,
        }
    }

    fn live(&self) -> Option<Arc<AcpSession>> {
        self.live.lock().expect("live").clone()
    }

    /// [EngineSession::start_turn]; P0-01.8: the start goes through the session's gate (a
    /// refusal starts no agent and declines with SEND_REFUSED), the turn through `gate`.
    async fn start_turn_with(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let starting = self.starting.lock().await;
        if self.stopped.load(Ordering::SeqCst) {
            return TurnStartResult::Declined {
                reason: "the agent process has ended".into(),
            };
        }
        if let Some(live) = self.live() {
            drop(starting);
            return live.start_turn_with(inputs, settings, gate).await;
        }
        if let Some(reason) = self.error.lock().expect("error").take() {
            return TurnStartResult::Declined { reason };
        }
        match self
            .factory
            .start_inner_gated(self.spec.clone(), self.session_gate.clone())
            .await
        {
            Ok(started) => {
                let live = Arc::new(started.session);
                *self.live.lock().expect("live") = Some(Arc::clone(&live));
                let mut agent_events = started.events;
                let events = self.events.clone();
                tokio::spawn(async move {
                    while let Some(event) = agent_events.recv().await {
                        if events.send(event).is_err() {
                            return;
                        }
                    }
                });
                drop(starting);
                live.start_turn_with(inputs, settings, gate).await
            }
            Err(failure) if is_refusal(&failure.error) => TurnStartResult::Declined {
                reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
            },
            Err(failure) => {
                for link in signin_links(failure.events) {
                    let _ = self.events.send(link);
                }
                TurnStartResult::Declined {
                    reason: failure.error.to_string(),
                }
            }
        }
    }
}

#[async_trait]
impl EngineSession for SigninPending {
    fn live_capabilities(&self) -> Option<ProviderCapabilities> {
        self.live()?.live_capabilities()
    }
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.start_turn_with(inputs, settings, None).await
    }

    /// P0-01.8: as [AcpSession], and the later start goes through the session's gate.
    fn send_gate_support(&self) -> bool {
        true
    }

    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        self.start_turn_with(inputs, settings, gate).await
    }

    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        match self.live() {
            Some(live) => live.steer(turn_id, inputs).await,
            None => SteerResult::Declined {
                reason: "the agent has not started".into(),
            },
        }
    }

    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        match self.live() {
            Some(live) => live.interrupt(turn_id).await,
            None => Ok(()),
        }
    }

    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        match self.live() {
            Some(live) => live.answer_request(key, answer).await,
            None => Err(EngineError::Unavailable(format!("no open request {key}"))),
        }
    }

    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        match self.live() {
            Some(live) => live.set_config(settings).await,
            // The next start applies the turn's settings.
            None => Ok(()),
        }
    }

    fn group_rss_bytes(&self) -> Option<u64> {
        self.live().and_then(|live| live.group_rss_bytes())
    }

    fn uses_os_group_rss(&self) -> bool {
        self.live().is_some_and(|live| live.uses_os_group_rss())
    }

    fn process_group_id(&self) -> Option<i32> {
        self.live().and_then(|live| live.process_group_id())
    }

    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<goat2_engine_api::SubagentDetail>, EngineError> {
        match self.live() {
            Some(live) => live.read_subagent_detail(item_id).await,
            None => Ok(None),
        }
    }

    fn program_status(&self) -> goat2_engine_api::ProgramStatus {
        self.live()
            .map_or(goat2_engine_api::ProgramStatus::Unknown, |live| {
                live.program_status()
            })
    }

    fn is_exited(&self) -> bool {
        self.stopped.load(Ordering::SeqCst) || self.live().is_some_and(|live| live.is_exited())
    }

    async fn shutdown(&self) {
        let _starting = self.starting.lock().await;
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        match self.live() {
            Some(live) => live.shutdown().await,
            None => {
                let _ = self.events.send(EngineEvent::Exited {
                    reason: "shutdown".into(),
                });
            }
        }
    }
}

pub struct StartedAcp {
    pub session: AcpSession,
    pub events: mpsc::UnboundedReceiver<EngineEvent>,
    pub engine_ref: EngineRef,
}

#[async_trait]
impl EngineFactory for AcpEngineFactory {
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.start_gated(spec, None).await
    }

    /// P0-01.8: the session's instructions go through `gate` wherever they are written (see
    /// [AcpEngineFactory::start_inner_gated]); the session keeps the gate for its first prompt
    /// and for a restart after a sign-in.
    fn send_gate_support(&self) -> bool {
        true
    }

    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        let factory = self.for_target(spec.instance.as_ref())?;
        let max_retries = if factory.probe || factory.sign_in.is_some() {
            0
        } else {
            factory.flavor.transient_open_retries()
        };
        let mut attempt = 0;
        loop {
            match factory.start_inner_gated(spec.clone(), gate.clone()).await {
                Ok(started) => {
                    return Ok(EngineHandle {
                        session: Box::new(started.session),
                        events: started.events,
                        engine_ref: started.engine_ref,
                    });
                }
                Err(failure) => {
                    // A refusal wrote nothing and is never retried here.
                    if is_refusal(&failure.error) {
                        return Err(failure.error);
                    }
                    let links = signin_links(failure.events);
                    if !links.is_empty() && !factory.probe {
                        return Ok(SigninPending::handle(
                            factory.into_owned(),
                            spec,
                            gate,
                            failure.error,
                            links,
                        ));
                    }
                    if failure.retryable && attempt < max_retries {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        continue;
                    }
                    return Err(failure.error);
                }
            }
        }
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.flavor.capabilities()
    }

    fn screen_approval_identity(&self) -> bool {
        self.flavor.screen_approval_identity()
    }

    /// The flavor's interactive CLI ([AcpFlavor::terminal_resume]) with the instance's launch
    /// program and environment (crate::terminal).
    fn terminal_resume(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        session: &goat2_contracts::EngineRef,
        engine: &goat2_contracts::EngineConfig,
    ) -> Result<goat2_engine_api::TerminalLaunch, EngineError> {
        let factory = self.for_target(Some(target))?;
        crate::terminal::launch(factory.flavor.as_ref(), target, session, engine)
    }

    /// v1's status check for the flavor's driver kind (see [crate::probe::probe_provider]): Grok
    /// and fx read their CLIs, Antigravity resolves its runtime without starting it, registry
    /// agents open a probe session. Failures are reported in the result, as v1 snapshots do.
    async fn probe(&self) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        Ok(crate::probe::probe_provider(self).await)
    }

    /// [Self::probe] for one instance: its launch settings apply over the factory's probe launch
    /// as `SessionSpec.launch` applies to sessions, and its home goes through
    /// [AcpEngineFactory::for_target] as a session's does (see [crate::probe::probe_instance]).
    async fn probe_instance(
        &self,
        target: &goat2_engine_api::ProviderTarget,
    ) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        crate::probe::probe_instance(self, target).await
    }

    /// [Self::probe_instance] with the probe's options: a refresh with
    /// `refresh_models` makes Antigravity check its model catalog again (see
    /// [crate::probe::probe_instance_with]).
    async fn probe_instance_with(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        options: &goat2_engine_api::ProbeOptions,
    ) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        crate::probe::probe_instance_with(self, target, options).await
    }

    async fn probe_instance_full(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        options: &goat2_engine_api::ProbeOptions,
    ) -> Result<goat2_engine_api::ProbeOutcome, EngineError> {
        crate::probe::probe_instance_full(self, target, options).await
    }

    async fn generate_text(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        request: goat2_engine_api::TextGenerationRequest,
    ) -> Result<Value, EngineError> {
        crate::text_generation::generate(self, target, request).await
    }

    /// Antigravity and Grok sign in from provider settings (v1 `makeAntigravityAuth`,
    /// `makeGrokAuth`); other flavors keep the trait's refusal.
    fn setup(&self) -> goat2_contracts::ProviderSetup {
        if self.flavor.antigravity_accounts().is_some() {
            return crate::agents::antigravity_sign_in::setup();
        }
        if self.flavor.grok_auth().is_some() {
            return crate::agents::grok_sign_in::setup();
        }
        goat2_contracts::ProviderSetup {
            can_authenticate: false,
            can_install: false,
            documentation_url: None,
        }
    }

    async fn auth_methods(
        &self,
        target: &goat2_engine_api::ProviderTarget,
    ) -> Result<Vec<goat2_contracts::ProviderAuthMethod>, EngineError> {
        if self.flavor.antigravity_accounts().is_some() {
            return crate::agents::antigravity_sign_in::methods_for_target(self, target);
        }
        if self.flavor.grok_auth().is_some() {
            return Ok(crate::agents::grok_sign_in::methods());
        }
        Err(EngineError::Unsupported("auth_methods".into()))
    }

    async fn auth_start(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        method_id: Option<String>,
        updates: mpsc::UnboundedSender<goat2_contracts::ProviderAuthState>,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        if self.flavor.antigravity_accounts().is_some() {
            return crate::agents::antigravity_sign_in::start(self, target, updates);
        }
        if self.flavor.grok_auth().is_some() {
            return crate::agents::grok_sign_in::start(self, target, method_id, updates);
        }
        Err(EngineError::Unsupported("auth_start".into()))
    }

    async fn auth_respond(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: goat2_contracts::ProviderAuthResponse,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        if self.flavor.antigravity_accounts().is_some() {
            return crate::agents::antigravity_sign_in::respond(
                self,
                target,
                flow_id,
                interaction_id,
                response,
            );
        }
        if self.flavor.grok_auth().is_some() {
            return crate::agents::grok_sign_in::respond(
                self,
                target,
                flow_id,
                interaction_id,
                response,
            );
        }
        Err(EngineError::Unsupported("auth_respond".into()))
    }

    async fn auth_cancel(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        flow_id: &str,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        if self.flavor.antigravity_accounts().is_some() {
            return crate::agents::antigravity_sign_in::cancel(self, target, flow_id);
        }
        if self.flavor.grok_auth().is_some() {
            return crate::agents::grok_sign_in::cancel(self, target, flow_id);
        }
        Err(EngineError::Unsupported("auth_cancel".into()))
    }

    async fn auth_logout(
        &self,
        target: &goat2_engine_api::ProviderTarget,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        if self.flavor.antigravity_accounts().is_some() {
            return crate::agents::antigravity_sign_in::logout(self, target).await;
        }
        if self.flavor.grok_auth().is_some() {
            return crate::agents::grok_sign_in::logout(self, target);
        }
        Err(EngineError::Unsupported("auth_logout".into()))
    }
}

impl AcpEngineFactory {
    /// [EngineFactory::start] returning the concrete [AcpSession].
    pub async fn start_acp(&self, spec: SessionSpec) -> Result<StartedAcp, EngineError> {
        self.for_target(spec.instance.as_ref())?
            .start_inner(spec)
            .await
            .map_err(|failure| failure.error)
    }

    /// [Self::start_acp], keeping what a probe needs when the start fails.
    pub(crate) async fn start_inner(&self, spec: SessionSpec) -> Result<StartedAcp, StartFailure> {
        self.start_inner_gated(spec, None).await
    }

    /// [Self::start_inner] for a session whose instructions carry GOAT memory (P0-01.8): a start
    /// the gate already refuses starts no process (NotAllowed(SEND_REFUSED)); the session/new,
    /// load or resume that carries the instructions (each retry too) is written only under a
    /// permit of `session_gate`, and the session keeps it for a first prompt that carries them.
    pub(crate) async fn start_inner_gated(
        &self,
        spec: SessionSpec,
        session_gate: Option<Arc<dyn SendGate>>,
    ) -> Result<StartedAcp, StartFailure> {
        let flavor = Arc::clone(&self.flavor);
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let mut launch = match launch_for(flavor.as_ref(), &spec) {
            Ok(launch) => launch,
            Err(error) => return Err(StartFailure::new(error, None, events_rx)),
        };
        // A sign-in run keeps the inherited values that look secret out of its failures and
        // links (P2-B fix round 3).
        if let Some(run) = &self.sign_in {
            run.keep_launch_secrets(launch.child_environment());
        }
        let agent_env = AgentEnv {
            set: launch
                .env_set
                .iter()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.to_string_lossy().into_owned(),
                    )
                })
                .collect(),
            removed: launch
                .env_remove
                .iter()
                .map(|k| k.to_string_lossy().into_owned())
                .collect(),
            removed_prefixes: launch.env_remove_prefixes.clone(),
        };
        let mut state = State::default();
        state.subagents.configure(
            spec.thread_id.clone(),
            flavor.driver(),
            spec.engine.provider_instance_id.as_str(),
        );

        let mut extra_secrets: Vec<String> = spec
            .external_mcp_servers
            .iter()
            .flat_map(goat2_engine_api::ResolvedExternalMcpServer::redactable_secret_values)
            .map(str::to_owned)
            .collect();
        if !spec.mcp.bearer_token.is_empty() {
            extra_secrets.push(crate::mcp::authorization(&spec));
            if spec.mcp.bearer_token.len() >= 8 {
                extra_secrets.push(spec.mcp.bearer_token.clone());
            }
        }
        extra_secrets.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        extra_secrets.dedup();

        // v1 adapter.ts:368-382: a session's client terminals start from the agent's environment.
        let terminals = (!self.probe && !self.text_generation)
            .then(|| flavor.client_terminals())
            .flatten()
            .map(|options| {
                crate::client_terminals::ClientTerminals::new(
                    options,
                    spec.engine.cwd.clone(),
                    crate::client_terminals::TerminalEnvironment {
                        set: agent_env.set.clone(),
                        removed: agent_env.removed.clone(),
                        removed_prefixes: agent_env.removed_prefixes.clone(),
                    },
                )
            });
        let skill_read_roots = collect_skill_read_roots(&spec.skills);
        let shared = Arc::new(Shared {
            flavor: Arc::clone(&flavor),
            provider_instance_key: spec.engine.provider_instance_id.to_string(),
            thread_id: spec.thread_id.clone(),
            provider_instance_id: spec.engine.provider_instance_id.clone(),
            provider_catalog_epoch: spec.provider_catalog_epoch,
            events: events_tx,
            state: Mutex::new(state),
            wake_gate: Mutex::new(()),
            policy: Mutex::new(RuntimePolicy {
                runtime_mode: spec.engine.runtime_mode.clone(),
                cwd: Some(spec.engine.cwd.clone()),
                // Intentionally empty: `RuntimePolicy.extra_roots` governs write confinement in
                // `AutoAcceptEdits` (`mutation_stays_in_workspace`). Host skill roots are strictly
                // read-only and live in `Shared.skill_read_roots` for `fs/read_text_file` instead.
                extra_roots: Vec::new(),
            }),
            session_id: OnceLock::new(),
            init: OnceLock::new(),
            conn: OnceLock::new(),
            child: tokio::sync::Mutex::new(None),
            pgid: OnceLock::new(),
            killer: OnceLock::new(),
            transport_failure: Mutex::new(None),
            closing: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            teardown_done: watch::channel(false).0,
            loading_session: AtomicBool::new(false),
            any_turn_started: AtomicBool::new(false),
            exited: AtomicBool::new(false),
            timeouts: self.timeouts.clone(),
            resolver: self.resolver.clone(),
            attachment_files: Mutex::new(Vec::new()),
            skill_read_roots,
            shutdown_tx: Mutex::new(None),
            advertised: watch::channel(0).0,
            mcp_over_acp: OnceLock::new(),
            probe: self.probe,
            suppress_instance_notifications: self.suppress_instance_notifications,
            text_generation: self.text_generation,
            url_auth: self.url_auth.clone(),
            url_auth_waits: Mutex::new(Vec::new()),
            last_stderr: Mutex::new(String::new()),
            last_exit: Mutex::new(None),
            agent_env,
            terminals,
            execute_grants: Mutex::new(ExecuteGrants::default()),
            deferred_finalize: self.deferred_finalize,
            background_command_hold: self.background_command_hold,
            idle_turn_settlement: (!self.probe)
                .then(|| {
                    self.idle_turn_settlement
                        .unwrap_or_else(|| flavor.idle_turn_settlement())
                })
                .flatten(),
            transcript_settlement: (!self.probe && !self.text_generation)
                .then(|| {
                    self.transcript_settlement
                        .unwrap_or_else(|| flavor.transcript_settlement())
                })
                .flatten(),
            cwd: spec.engine.cwd.clone(),
            program: launch.program.clone(),
            tool_redaction: Arc::new(
                crate::tool_redaction::ToolRedaction::new(
                    &spec.mcp.bearer_token,
                    spec.instance.as_ref().and_then(|i| i.home.as_deref()),
                )
                .with_extra_secrets(extra_secrets.iter().map(String::as_str)),
            ),
            extra_secrets: extra_secrets.clone(),
            launch_nonce: launch_nonce(),
            gated: Arc::default(),
            session_gate: session_gate.clone(),
            send_refused: AtomicBool::new(false),
            program_status_check: flavor.session_program_status_check(&spec),
        });

        let stderr_hook = {
            let weak = Arc::downgrade(&shared);
            let flavor = Arc::clone(&flavor);
            let sign_in = self.sign_in.clone();
            Arc::new(move |line: &str| {
                // A sign-in run watches for a sign-in link while `authenticate` runs.
                if let Some(run) = &sign_in {
                    run.stderr_line(line);
                }
                let event = flavor.stderr_line(line);
                if event == StderrLine::Ignore {
                    return;
                }
                if let Some(shared) = weak.upgrade() {
                    match event {
                        StderrLine::Ignore => {}
                        StderrLine::AuthUrl(url) => shared.auth_required(Some(url), None),
                        StderrLine::Fail(message) => shared.fail_process(message),
                    }
                }
            }) as crate::process::StderrHook
        };
        // Wire the live session's GOAT MCP endpoint and `acp-mcp-call` launcher into the spawned
        // ACP process environment (never argv, never probes/text-gen/sign-in, and kept out of
        // `agent_env` / `ClientTerminals`).
        if !self.probe
            && !self.text_generation
            && self.sign_in.is_none()
            && !spec.mcp.url.is_empty()
        {
            let mut set_env = |key: &str, value: String| {
                launch.env_set.retain(|(k, _)| k != key);
                launch.env_set.push((key.into(), value.into()));
            };
            set_env(crate::mcp::BRIDGE_ENDPOINT_ENV, spec.mcp.url.clone());
            set_env(
                crate::mcp::BRIDGE_AUTHORIZATION_ENV,
                crate::mcp::authorization(&spec),
            );
            if let Some(bridge) = self.mcp_bridge.as_ref()
                && bridge.args.is_empty()
            {
                set_env(
                    crate::mcp::BRIDGE_CALL_ENV,
                    bridge.program.to_string_lossy().into_owned(),
                );
            }
        }
        // The launch carries no memory; this only keeps a start the gate already refuses from
        // starting an agent (the permit is dropped right after the check).
        if let Some(gate) = &session_gate
            && gate.acquire().await.is_err()
        {
            return Err(StartFailure::new(refused(), None, events_rx));
        }
        let mut child =
            ChildProcess::spawn_with_stderr_and_secrets(&launch, Some(stderr_hook), extra_secrets)
                .map_err(|e| {
                    let homes = crate::stderr::home_directories();
                    EngineError::Unavailable(launch.spawn_error_message(&e, &homes))
                })?;
        if let Ok(pgid) = i32::try_from(child.pid()) {
            let _ = shared.pgid.set(pgid);
        }
        let _ = shared.killer.set(child.killer());
        let stdin = child
            .take_stdin()
            .ok_or_else(|| EngineError::StartFailed("no stdin".into()))?;
        let stdout = child
            .take_stdout()
            .ok_or_else(|| EngineError::StartFailed("no stdout".into()))?;
        *shared.child.lock().await = Some(child);

        // Transport: newline-delimited JSON with the flavor looking at every stdout line first.
        // P0-01.8: one writer task owns stdin; gated requests wait there for their permit while
        // other lines keep going (crate::send_gate).
        let (writer_tx, writer_rx) = mpsc::unbounded_channel();
        tokio::spawn(crate::send_gate::write_lines(
            stdin,
            writer_rx,
            Arc::clone(&shared.gated),
            self.write_hook.clone(),
        ));
        let outgoing = crate::send_gate::sink(writer_tx, Arc::clone(&shared.gated));
        let incoming = {
            let weak = Arc::downgrade(&shared);
            let flavor = Arc::clone(&flavor);
            let reader = tokio::io::BufReader::new(stdout);
            futures::stream::unfold(reader, move |mut reader| {
                let weak = weak.clone();
                let flavor = Arc::clone(&flavor);
                async move {
                    loop {
                        let line = match read_frame(&mut reader).await {
                            Ok(Some(line)) => line,
                            Ok(None) => return None,
                            Err(error) => {
                                if error.kind() == std::io::ErrorKind::InvalidData
                                    && let Some(shared) = weak.upgrade()
                                {
                                    *shared.transport_failure.lock().expect("failure") =
                                        Some(error.to_string());
                                }
                                return Some((Err(error), reader));
                            }
                        };
                        let line = line.trim_end_matches(['\r', '\n']).to_owned();
                        if line.trim().is_empty() {
                            continue;
                        }
                        match flavor.stdout_line(&line) {
                            StdoutLine::Json => {
                                if line.trim_start().starts_with('{') {
                                    return Some((Ok(line), reader));
                                }
                                // Not JSON-RPC (a log line): v1 drops these before decoding.
                            }
                            StdoutLine::Drop => {}
                            StdoutLine::AuthUrl(url) => {
                                if let Some(shared) = weak.upgrade() {
                                    shared.auth_required(Some(url), None);
                                }
                            }
                            StdoutLine::Fail(message) => {
                                if let Some(shared) = weak.upgrade() {
                                    *shared.transport_failure.lock().expect("failure") =
                                        Some(message.clone());
                                }
                                return Some((Err(std::io::Error::other(message)), reader));
                            }
                        }
                    }
                }
            })
        };
        let transport = Lines::new(Box::pin(outgoing), Box::pin(incoming));

        let (conn_tx, conn_rx) = oneshot::channel::<Conn>();
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        *shared.shutdown_tx.lock().expect("shutdown") = Some(shutdown_tx);
        let notif_shared = Arc::downgrade(&shared);
        let req_shared = Arc::downgrade(&shared);
        // Raw builder (no version guard): GOAT offers ACP v2 as GOAT 1 did and speaks whichever
        // version the agent answers; a `.v1()` connection rewrites `initialize` to version 1.
        let builder = agent_client_protocol::Builder::new(Client)
            .name("goat")
            .on_receive_notification(
                async move |message: UntypedMessage, _cx| {
                    if let Some(shared) = notif_shared.upgrade() {
                        let (method, params) = message.into_parts();
                        shared.on_notification(&method, params);
                    }
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                async move |message: UntypedMessage, responder: ValueResponder, _cx| {
                    match req_shared.upgrade() {
                        Some(shared) => {
                            let (method, params) = message.into_parts();
                            shared.on_request(&method, params, responder);
                            Ok(())
                        }
                        None => responder
                            .respond_with_error(agent_client_protocol::Error::internal_error()),
                    }
                },
                agent_client_protocol::on_receive_request!(),
            );
        let exit_shared = Arc::downgrade(&shared);
        tokio::spawn(async move {
            let result = builder
                .connect_with(transport, async move |cx: Conn| {
                    let _ = conn_tx.send(cx.clone());
                    tokio::select! {
                        _ = shutdown_rx => {}
                        _ = cx.incoming_closed() => {}
                    }
                    Ok(())
                })
                .await;
            if let Some(shared) = exit_shared.upgrade() {
                if shared.stopping.swap(true, Ordering::SeqCst) {
                    return;
                }
                if let Some(bridge) = shared.mcp_over_acp.get() {
                    bridge.dispose().await;
                }
                let stderr = match shared.child.lock().await.as_ref() {
                    Some(child) => {
                        child.wait_stderr_closed(Duration::from_secs(2)).await;
                        child.stderr_tail()
                    }
                    None => String::new(),
                };
                // Kept for a handshake that fails because of this exit (sanitized already).
                *shared.last_stderr.lock().expect("stderr") = stderr.clone();
                let exit_summary = if let Some(mut child) = shared.child.lock().await.take() {
                    Some(child.shutdown().await)
                } else {
                    None
                };
                let exit_label = exit_summary
                    .as_ref()
                    .and_then(|summary| summary.status)
                    .map(|status| status.to_string());
                *shared.last_exit.lock().expect("exit") = exit_label.clone();
                let reason = match (result, exit_label) {
                    (Ok(()), Some(status)) => format!("the agent exited ({status})"),
                    (Ok(()), None) => "the agent closed its connection".to_owned(),
                    (Err(error), Some(status)) => {
                        format!("connection failed ({status}): {error}")
                    }
                    (Err(error), None) => format!("connection failed: {error}"),
                };
                let tail = stderr.lines().last().unwrap_or_default().to_owned();
                shared.on_exit(if tail.is_empty() {
                    reason
                } else {
                    format!("{reason} ({tail})")
                });
                shared.teardown_done.send_replace(true);
            }
        });
        let conn = match conn_rx.await {
            Ok(conn) => conn,
            Err(_) => {
                shared.stop("start failed".into()).await;
                let exit_status = shared.last_exit.lock().expect("exit").clone();
                let tail = shared.last_stderr.lock().expect("stderr").clone();
                let detail = match exit_status {
                    Some(status) => {
                        format!("agent exited before initialize completed ({status})")
                    }
                    None => "ACP connection did not open".to_owned(),
                };
                let message = if tail.is_empty() {
                    detail
                } else {
                    format!("{detail}\n{tail}")
                };
                return Err(StartFailure::new(
                    EngineError::StartFailed(crate::stderr::redact_extra_secrets(
                        &message,
                        &shared.extra_secrets,
                    )),
                    None,
                    events_rx,
                )
                .retryable(true));
            }
        };
        let _ = shared.conn.set(conn);

        match self.handshake(&shared, &spec).await {
            Ok(engine_ref) => Ok(StartedAcp {
                session: AcpSession {
                    shared: Arc::clone(&shared),
                },
                events: events_rx,
                engine_ref,
            }),
            Err(failure) => {
                shared.stop("start failed".into()).await;
                Err(
                    StartFailure::new(failure.error, shared.init.get().cloned(), events_rx)
                        .retryable(failure.retryable),
                )
            }
        }
    }

    async fn handshake(
        &self,
        shared: &Arc<Shared>,
        spec: &SessionSpec,
    ) -> Result<EngineRef, HandshakeFailure> {
        let flavor = &self.flavor;
        // A failed handshake usually means the agent exited: its stderr and reaped exit status are
        // collected first (bounded) so the error carries its last words and exit status, sanitized
        // (v1 AcpProcessExitedError + T3Code #48917).
        let exit_diagnostic = || async {
            if shared.stopping.load(Ordering::SeqCst) {
                let _ = tokio::time::timeout(Duration::from_secs(2), shared.wait_teardown()).await;
            }
            let (tail, exit_status) = {
                let mut child = shared.child.lock().await;
                match child.as_mut() {
                    Some(child) => {
                        child.wait_stderr_closed(Duration::from_secs(2)).await;
                        let exit_status = child.try_exit_status().map(|s| s.to_string());
                        if let Some(status) = &exit_status {
                            let mut recorded = shared.last_exit.lock().expect("exit");
                            if recorded.is_none() {
                                *recorded = Some(status.clone());
                            }
                        }
                        (
                            child.stderr_tail(),
                            exit_status.or_else(|| shared.last_exit.lock().expect("exit").clone()),
                        )
                    }
                    // The exit task already took the process; it kept both stderr tail and exit.
                    None => (
                        shared.last_stderr.lock().expect("stderr").clone(),
                        shared.last_exit.lock().expect("exit").clone(),
                    ),
                }
            };
            // The flavor's reason for ending the connection goes last, so it is never cut off.
            let stderr = match shared.transport_failure.lock().expect("failure").clone() {
                Some(failure) if tail.is_empty() => failure,
                Some(failure) => format!("{tail}\n{failure}"),
                None => tail,
            };
            (stderr, exit_status)
        };
        // initialize (v1 AcpSessionRuntime.ts:995-1009, :1427-1442).
        let caps = flavor.client_capabilities();
        let client_caps = ClientCapabilities::new()
            .fs(FileSystemCapabilities::new()
                .read_text_file(caps.read_text_file)
                .write_text_file(caps.write_text_file))
            .terminal(caps.terminal || shared.terminals.is_some());
        let mut init_params = {
            let mut request = InitializeRequest::new(ProtocolVersion::V1).client_info(
                Implementation::new("goat", self.client_version.clone()).title("GOAT".to_owned()),
            );
            if let Some(meta) = meta_of(flavor.initialize_meta()) {
                request = request.meta(meta);
            }
            request = request.client_capabilities(client_caps);
            let mut params = json_or_null(&request);
            // v1 AcpSessionRuntime.ts:1427 offers ACP v2; the agent answers the version it speaks
            // (1 or 2) and [InitializeInfo::protocol_version] keeps that answer. The crate's
            // `ProtocolVersion::V2` needs its preview feature, so the number is written here.
            params["protocolVersion"] = json!(OFFERED_PROTOCOL_VERSION);
            params
        };
        // v1 clientCapabilitiesMeta (adapter.ts:1018): agent-specific opt-ins (Devin, Copilot).
        if let Some(meta) = flavor.client_capabilities_meta()
            && let Some(caps) = init_params
                .get_mut("clientCapabilities")
                .and_then(Value::as_object_mut)
        {
            caps.insert("_meta".into(), Value::Object(meta));
        }
        // ACP v1 agents send notices only to clients that advertise them; GOAT answers form and
        // url elicitations (v1 clientCapabilities.elicitation).
        if let Some(caps) = init_params
            .get_mut("clientCapabilities")
            .and_then(Value::as_object_mut)
        {
            let session = caps.entry("session").or_insert_with(|| json!({}));
            if let Some(session) = session.as_object_mut() {
                session.insert("notices".into(), json!({}));
            }
            caps.insert("elicitation".into(), json!({"form": {}, "url": {}}));
            if self.probe || self.sign_in.is_some() {
                // v1 probe.ts:425 and auth.ts:96: advertise terminal auth when PTY is available.
                caps.insert("auth".into(), json!({"terminal": cfg!(unix)}));
            }
        }
        let init_value = match shared
            .request("initialize", init_params, self.timeouts.request)
            .await
        {
            Ok(value) => value,
            Err(error) => {
                if let Some(run) = &self.sign_in {
                    return Err(HandshakeFailure::permanent(run.agent_failure(
                        run.initialize_failure(),
                        &error.message,
                        error.data.as_ref(),
                    )));
                }
                let (tail, exit_status) = exit_diagnostic().await;
                let has_protocol_failure =
                    shared.transport_failure.lock().expect("failure").is_some();
                let err = handshake_error_with_exit(
                    "initialize",
                    error,
                    &tail,
                    exit_status.as_deref(),
                    &shared.extra_secrets,
                );
                return Err(if has_protocol_failure {
                    HandshakeFailure::permanent(err)
                } else {
                    HandshakeFailure::transient(err)
                });
            }
        };
        let init = InitializeInfo::from_value(&init_value);
        let _ = shared.init.set(init.clone());
        if let Some(message) = unsupported_protocol_version(&init) {
            return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                message,
            )));
        }
        if let Some(message) = flavor.initialize_refusal(&init) {
            return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                message,
            )));
        }
        // Layer-1 capability probe (`D-2026-12-01-R` §9.5 #4): always emit after `initialize`
        // so the host's 2-second probe waiter resolves immediately even when the flag is absent.
        let (has_native_code_mode, source) = match init.native_code_mode {
            Some(flag) => (flag, "acp_initialize_meta"),
            None => (false, "acp_initialize_absent"),
        };
        emit(
            shared,
            EngineEvent::NativeCodeModeDetected {
                has_native_code_mode,
                source: source.into(),
            },
        );
        if let Some(run) = &self.sign_in {
            self.sign_in_step(shared, &init, run).await?;
        }

        // A probe never signs in, eagerly or on demand (v1 probe.ts:418-432; review 1 finding 3).
        if let (false, AuthPolicy::Eager { method_id }) = (self.probe, flavor.auth_policy_for(spec))
        {
            let request = AuthenticateRequest::new(method_id.clone());
            if let Err(error) = shared
                .request(
                    "authenticate",
                    json_or_null(&request),
                    self.timeouts.request,
                )
                .await
            {
                match flavor.auth_failure(i32::from(error.code), &error.message) {
                    AuthFailure::Default => {
                        let detail = crate::stderr::redact_extra_secrets(
                            &format!("Sign-in with {method_id} failed: {error}"),
                            &shared.extra_secrets,
                        );
                        shared.auth_required(None, Some(detail));
                        return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                            crate::stderr::redact_extra_secrets(
                                &format!("authenticate: {error}"),
                                &shared.extra_secrets,
                            ),
                        )));
                    }
                    AuthFailure::SignIn(message) => {
                        shared.auth_required(None, Some(message.clone()));
                        return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                            message,
                        )));
                    }
                    AuthFailure::Plain => {
                        let (tail, exit_status) = exit_diagnostic().await;
                        let has_protocol_failure =
                            shared.transport_failure.lock().expect("failure").is_some();
                        let err = handshake_error_with_exit(
                            "authenticate",
                            error,
                            &tail,
                            exit_status.as_deref(),
                            &shared.extra_secrets,
                        );
                        return Err(if has_protocol_failure {
                            HandshakeFailure::permanent(err)
                        } else {
                            HandshakeFailure::transient(err)
                        });
                    }
                }
            }
        }

        // Instructions: the ACP system prompt when the agent takes one, the flavor's own channel,
        // otherwise in front of the first prompt (with the preamble).
        let instructions = spec.instructions.clone().unwrap_or_default();
        let has_bridge_call = self
            .mcp_bridge
            .as_ref()
            .is_some_and(|bridge| bridge.args.is_empty());
        let (append, first_message_preamble) = with_acp_tool_fallback(
            instructions
                .append_system_prompt
                .clone()
                .filter(|s| !s.trim().is_empty()),
            instructions
                .first_message_preamble
                .clone()
                .filter(|s| !s.trim().is_empty()),
            !self.probe && !self.text_generation && !spec.mcp.url.is_empty(),
            has_bridge_call,
        );
        let via_meta = append.is_some() && flavor.instructions_in_session_meta(&init);
        let via_system_prompt = append.is_some() && !via_meta && init.system_prompt;
        let mut preamble_parts = Vec::new();
        if let Some(text) = &append
            && !via_meta
            && !via_system_prompt
        {
            preamble_parts.push(text.clone());
        }
        if let Some(text) = first_message_preamble {
            preamble_parts.push(text);
        }
        let meta = meta_of(flavor.session_meta(&init, append.as_deref()));
        let system_prompt = via_system_prompt.then(|| {
            SystemPrompt::new(vec![ContentBlock::Text(TextContent::new(
                append.clone().unwrap_or_default(),
            ))])
        });
        let mcp_servers =
            crate::mcp::mcp_servers_for(&init, spec, flavor.as_ref(), self.mcp_bridge.as_ref())?;
        if mcp_servers
            .iter()
            .any(|s| matches!(s, agent_client_protocol::v1::schema::McpServer::Acp(_)))
        {
            let _ = shared
                .mcp_over_acp
                .set(Arc::new(crate::mcp_over_acp::McpOverAcp::new(
                    spec.mcp.url.clone(),
                    crate::mcp::authorization(spec),
                )));
        }

        // P0-01.8: the session/new, load or resume that carries the instructions (a system prompt
        // or the flavor's session meta) is written only under a permit of the session's gate,
        // each retry below too; otherwise they go in front of the first prompt (its gate).
        let setup_gate = (via_meta || via_system_prompt)
            .then(|| shared.session_gate.clone())
            .flatten();
        let mut resume_id = spec
            .resume
            .as_ref()
            // An empty id is no session (a start that never opened one, [SigninPending]).
            .filter(|r| r.driver == flavor.engine_driver() && !r.id.is_empty())
            .map(|r| r.id.clone());
        let setup_once = |resume_target: Option<String>| {
            let mcp_servers = mcp_servers.clone();
            let system_prompt = system_prompt.clone();
            let meta = meta.clone();
            let cwd = spec.engine.cwd.clone();
            let init = init.clone();
            let timeouts = self.timeouts.clone();
            let shared = Arc::clone(shared);
            let flavor = Arc::clone(flavor);
            let gate = setup_gate.clone();
            async move {
                if let Some(session_id) = resume_target {
                    let method = match flavor.resume_method() {
                        Some(ResumeMethod::Resume) if init.session_resume => "session/resume",
                        Some(ResumeMethod::Load) if init.load_session => "session/load",
                        _ if init.load_session => "session/load",
                        _ if init.session_resume => "session/resume",
                        _ => {
                            return Err(agent_client_protocol::Error::new(
                                agent_client_protocol::ErrorCode::METHOD_NOT_FOUND,
                                "ACP agent does not advertise session/load or session/resume support",
                            ));
                        }
                    };
                    let params = if method == "session/load" {
                        let mut request = LoadSessionRequest::new(session_id.clone(), cwd)
                            .mcp_servers(mcp_servers);
                        if let Some(prompt) = system_prompt {
                            request = request.system_prompt(prompt);
                        }
                        if let Some(meta) = meta {
                            request = request.meta(meta);
                        }
                        json_or_null(&request)
                    } else {
                        let mut request = ResumeSessionRequest::new(session_id.clone(), cwd)
                            .mcp_servers(mcp_servers);
                        if let Some(prompt) = system_prompt {
                            request = request.system_prompt(prompt);
                        }
                        if let Some(meta) = meta {
                            request = request.meta(meta);
                        }
                        json_or_null(&request)
                    };
                    let timeout = if method == "session/load" {
                        timeouts.session_load
                    } else {
                        timeouts.request
                    };
                    let _load_guard = (method == "session/load")
                        .then(|| LoadingSessionGuard::enter(&shared.loading_session));
                    let value = shared
                        .request_gated(method, params, timeout, gate.as_ref())
                        .await?;
                    Ok(SessionSetup::from_value(&value, Some(&session_id)).unwrap_or_default())
                } else {
                    let mut request = NewSessionRequest::new(cwd).mcp_servers(mcp_servers);
                    if let Some(prompt) = system_prompt {
                        request = request.system_prompt(prompt);
                    }
                    if let Some(meta) = meta {
                        request = request.meta(meta);
                    }
                    let value = shared
                        .request_gated(
                            "session/new",
                            json_or_null(&request),
                            timeouts.request,
                            gate.as_ref(),
                        )
                        .await?;
                    SessionSetup::from_value(&value, None).ok_or_else(|| {
                        agent_client_protocol::Error::new(
                            agent_client_protocol::ErrorCode::INTERNAL_ERROR,
                            "session/new returned no sessionId",
                        )
                    })
                }
            }
        };
        // A refusal wrote nothing: the start is NotAllowed(SEND_REFUSED), never retried or
        // signed in again.
        let was_refused = || shared.send_refused.load(Ordering::SeqCst);
        let setup = match setup_once(resume_id.clone()).await {
            Ok(setup) => setup,
            Err(_) if was_refused() => return Err(HandshakeFailure::permanent(refused())),
            // v1 auth.ts:294-304,320-326: the session check after sign-in.
            Err(error) if self.sign_in.is_some() => {
                let run = self.sign_in.as_ref().expect("checked");
                return Err(HandshakeFailure::permanent(run.agent_failure(
                    run.verify_failure(),
                    &error.message,
                    error.data.as_ref(),
                )));
            }
            Err(error) if is_auth_required(&error) && self.probe => {
                return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                    format!("{AUTH_REQUIRED_PREFIX}: {error}"),
                )));
            }
            Err(error) if is_auth_required(&error) => {
                // v1 authenticateAfterRequired (AcpSessionRuntime.ts:1505-1555).
                // v1 uses the configured `authMethodId` whether or not it authenticated eagerly.
                let configured = match flavor.auth_policy_for(spec) {
                    AuthPolicy::OnRequired { method_id } => method_id,
                    AuthPolicy::Eager { method_id } => Some(method_id),
                };
                let method = match &configured {
                    Some(id) => init.auth_methods.iter().find(|m| &m.id == id).cloned(),
                    None => init
                        .auth_methods
                        .iter()
                        .find(|m| m.kind.is_none() || m.kind.as_deref() == Some("agent"))
                        .cloned(),
                };
                // v1 AcpSessionRuntime.ts:1514-1527: when the agent lists its sign-in methods, a
                // configured method it does not name is refused before any authenticate; only an
                // agent without a list gets the configured id as is (final review finding 11).
                if let Some(id) = &configured
                    && method.is_none()
                    && init.raw.get("authMethods").is_some_and(Value::is_array)
                {
                    return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                        format!(
                            "authenticate {id}: ACP agent did not advertise configured authentication method \"{id}\""
                        ),
                    )));
                }
                let method_id = method.as_ref().map(|m| m.id.clone()).or(configured);
                let Some(method_id) = method_id else {
                    shared.auth_required(
                        None,
                        Some(format!("{} needs you to sign in: {error}", flavor.driver())),
                    );
                    return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                        format!("authentication required: {error}"),
                    )));
                };
                if let Some(kind) = method.as_ref().and_then(|m| m.kind.clone())
                    && kind != "agent"
                {
                    shared.auth_required(None, Some(format!(
                        "ACP authentication method \"{method_id}\" requires {kind} authentication, which cannot run inside a headless provider session"
                    )));
                    return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                        format!("authentication method {method_id} needs {kind}"),
                    )));
                }
                let request = AuthenticateRequest::new(method_id.clone());
                if let Err(auth_error) = shared
                    .request(
                        "authenticate",
                        json_or_null(&request),
                        self.timeouts.request,
                    )
                    .await
                {
                    if let AuthFailure::SignIn(message) =
                        flavor.auth_failure(i32::from(auth_error.code), &auth_error.message)
                    {
                        shared.auth_required(None, Some(message.clone()));
                        return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                            message,
                        )));
                    }
                    shared.auth_required(
                        None,
                        Some(format!("Sign in to {}: {auth_error}", flavor.driver())),
                    );
                    return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                        format!("authenticate {method_id}: {auth_error}"),
                    )));
                }
                match setup_once(resume_id.clone()).await {
                    Ok(setup) => setup,
                    Err(_) if was_refused() => {
                        return Err(HandshakeFailure::permanent(refused()));
                    }
                    Err(e) => {
                        // v1 `requiresSignIn` (adapter.ts:8419): still unsigned after sign-in.
                        if let AuthFailure::SignIn(message) =
                            flavor.auth_failure(i32::from(e.code), &e.message)
                        {
                            shared.auth_required(None, Some(message.clone()));
                            return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                                message,
                            )));
                        }
                        return Err(HandshakeFailure::permanent(EngineError::StartFailed(
                            crate::stderr::redact_extra_secrets(
                                &format!("session setup after sign-in: {e}"),
                                &shared.extra_secrets,
                            ),
                        )));
                    }
                }
            }
            Err(error)
                if !self.probe
                    && resume_id.is_some()
                    && flavor.transient_open_retries() > 0
                    && is_stale_session_error(&error) =>
            {
                // Stale/missing resumed session (e.g. after hard process kill or account
                // re-login): fall back cleanly to a fresh session so the thread is never trapped.
                resume_id = None;
                match setup_once(None).await {
                    Ok(setup) => setup,
                    Err(_) if was_refused() => {
                        return Err(HandshakeFailure::permanent(refused()));
                    }
                    Err(e) => {
                        let (tail, exit_status) = exit_diagnostic().await;
                        return Err(HandshakeFailure::transient(handshake_error_with_exit(
                            "session setup",
                            e,
                            &tail,
                            exit_status.as_deref(),
                            &shared.extra_secrets,
                        )));
                    }
                }
            }
            Err(error) => {
                let is_unsupported_resume = error.code
                    == agent_client_protocol::ErrorCode::METHOD_NOT_FOUND
                    && resume_id.is_some();
                let has_protocol_failure =
                    shared.transport_failure.lock().expect("failure").is_some();
                let (tail, exit_status) = exit_diagnostic().await;
                let err = handshake_error_with_exit(
                    "session setup",
                    error,
                    &tail,
                    exit_status.as_deref(),
                    &shared.extra_secrets,
                );
                return Err(if is_unsupported_resume || has_protocol_failure {
                    HandshakeFailure::permanent(err)
                } else {
                    HandshakeFailure::transient(err)
                });
            }
        };
        let session_id = setup.session_id.clone();
        let _ = shared.session_id.set(session_id.clone());
        let opened = {
            let mut state = shared.state.lock().expect("state");
            state.subagents.set_session(&session_id);
            state.modes = setup.modes.clone().or_else(|| parse_modes(&setup.raw));
            if !state.config_options_from_update {
                state.config_options = setup.config_options.clone();
            }
            let opened = SessionSetup {
                config_options: state.config_options.clone(),
                ..setup.clone()
            };
            state.setup = setup;
            // A resumed session already holds what its first prompt carried.
            state.preamble = (resume_id.is_none() && !preamble_parts.is_empty())
                .then(|| preamble_parts.join("\n\n"));
            opened
        };
        if shared.probe || shared.suppress_instance_notifications {
            flavor.session_started_with_logout(
                &opened,
                resume_id.is_some(),
                init.agent_version.as_deref(),
                init.auth_logout,
            );
        } else {
            flavor.session_started_for_instance(
                &shared.provider_instance_key,
                &opened,
                resume_id.is_some(),
                init.agent_version.as_deref(),
                init.auth_logout,
            );
        }
        // Commands can arrive before session/new completes. Publish again after the account
        // becomes visible to probes so an early refresh cannot lose the advertisement.
        let commands = shared
            .state
            .lock()
            .expect("state")
            .available_commands
            .clone();
        if let Some(commands) = commands {
            flavor.available_commands_updated(&shared.provider_instance_key, &commands);
        }
        let settings = TurnSettings {
            interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
            run_id: None,
            model_selection: spec.engine.model_selection.clone(),
            runtime_mode: spec.engine.runtime_mode.clone(),
        };
        shared
            .apply_settings(&settings)
            .await
            .map_err(|reason| HandshakeFailure::permanent(EngineError::StartFailed(reason)))?;
        Ok(EngineRef {
            driver: flavor.engine_driver(),
            id: session_id,
        })
    }

    /// v1 provider-acp-registry auth.ts on this process, right after `initialize`: method
    /// discovery (:135-180), sign-in (:277-327) or sign-out (:336-353). A sign-in goes on to the
    /// session check (v1 `runtime.start()`); discovery and sign-out stop here.
    async fn sign_in_step(
        &self,
        shared: &Arc<Shared>,
        init: &InitializeInfo,
        run: &crate::sign_in::SignInRun,
    ) -> Result<(), EngineError> {
        use crate::sign_in::{SignInAction, SignInOutcome};
        match run.action() {
            SignInAction::Discover => Err(run.finish(SignInOutcome::Discovered(init.raw.clone()))),
            SignInAction::Logout => {
                // v1 AcpSessionRuntime.ts:1970-1979: only an agent that advertises logout is
                // asked; one that does not is reported as such (GOAT still forgets the sign-in).
                let advertised = init
                    .raw
                    .pointer("/agentCapabilities/auth/logout")
                    .is_some_and(|v| !v.is_null());
                if !advertised {
                    return Err(run.finish(SignInOutcome::LogoutUnsupported));
                }
                let failed = shared
                    .request("logout", json!({}), self.timeouts.request)
                    .await
                    .err();
                Err(match failed {
                    None => run.finish(SignInOutcome::SignedOut),
                    Some(error) => run.agent_failure(
                        "This ACP agent could not sign out. It may not advertise logout support.",
                        &error.message,
                        error.data.as_ref(),
                    ),
                })
            }
            SignInAction::VerifySession => {
                run.verifying();
                Ok(())
            }
            SignInAction::Authenticate { method_id } => {
                let Some(method) = init.auth_methods.iter().find(|m| &m.id == method_id) else {
                    return Err(
                        run.fail("The agent no longer advertises this sign-in method.".into())
                    );
                };
                match method.kind.as_deref() {
                    None | Some("agent") => {
                        let request = AuthenticateRequest::new(method_id.clone());
                        // GOAT 2 addition: a sign-in link the agent prints on stderr meanwhile
                        // reaches the flow (Cline's device-code login). v1 waits for the agent
                        // here without a request timeout of its own, within the flow's five
                        // minutes (auth.ts:308-315, providerAuthFlow.ts:80): a person may take
                        // longer than a minute to finish the sign-in in the browser.
                        run.authenticating(true);
                        let answered = shared
                            .request(
                                "authenticate",
                                json_or_null(&request),
                                crate::sign_in::SIGN_IN_TIMEOUT,
                            )
                            .await;
                        run.authenticating(false);
                        if let Err(error) = answered {
                            return Err(run.agent_failure(
                                "The ACP agent could not complete sign-in.",
                                &error.message,
                                error.data.as_ref(),
                            ));
                        }
                    }
                    // v1 auth.ts:210-214 without a PTY (GOAT 2 has no login terminal).
                    Some("terminal") => {
                        return Err(run.fail(
                            "Interactive provider login is unavailable on this environment.".into(),
                        ));
                    }
                    // v1 auth.ts:317-318: env_var methods use the instance environment; their
                    // ID never goes to authenticate.
                    Some(_) => {}
                }
                run.verifying();
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod external_mcp_redaction_tests {
    use super::*;

    #[test]
    fn handshake_error_scrubs_opaque_external_stdio_secrets_without_poisoning_benign_values() {
        let server = goat2_engine_api::ResolvedExternalMcpServer {
            name: "fs".into(),
            provider_name: "fs_goat".into(),
            transport: goat2_engine_api::ExternalMcpTransport::Stdio {
                command: "npx".into(),
                args: vec![],
                env: [
                    ("DEBUG".to_owned(), "1".to_owned()),
                    ("NODE_ENV".to_owned(), "production".to_owned()),
                    (
                        "DB_SECRET".to_owned(),
                        "opaque-acp-rpc-secret-999".to_owned(),
                    ),
                ]
                .into(),
            },
        };
        let extra: Vec<String> = server
            .redactable_secret_values()
            .map(str::to_owned)
            .collect();
        let rpc_err = agent_client_protocol::Error::internal_error()
            .data("step 1 in production failed: opaque-acp-rpc-secret-999");
        let err = handshake_error(
            "session setup",
            rpc_err,
            "stderr line 1 in production: opaque-acp-rpc-secret-999",
            &extra,
        );
        let msg = err.to_string();
        assert!(!msg.contains("opaque-acp-rpc-secret-999"), "{msg}");
        assert!(msg.contains("step 1 in production"), "{msg}");
        assert!(msg.contains("[redacted]"), "{msg}");
    }

    #[test]
    fn launch_for_propagates_safe_skill_env_and_drops_secrets() {
        struct SkillEnvFlavor;
        impl AcpFlavor for SkillEnvFlavor {
            fn driver(&self) -> &str {
                "antigravity"
            }
            fn engine_driver(&self) -> goat2_contracts::EngineDriver {
                goat2_contracts::EngineDriver::Antigravity
            }
            fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
                crate::capabilities::acp_base_capabilities()
            }
            fn launch(
                &self,
                _spec: &SessionSpec,
            ) -> Result<crate::flavor::LaunchCommand, EngineError> {
                Ok(crate::flavor::LaunchCommand::new(
                    "mock-acp",
                    Vec::<String>::new(),
                ))
            }
        }
        let flavor = SkillEnvFlavor;
        let mut spec = SessionSpec {
            provider_catalog_epoch: 0,
            thread_id: ThreadId::new("th-acp-skills"),
            engine: goat2_contracts::EngineConfig {
                interaction_mode: None,
                provider_instance_id: goat2_contracts::ProviderInstanceId::new("antigravity"),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: goat2_contracts::ProviderInstanceId::new("antigravity"),
                    model: "gemini-4-neon".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
                cwd: "/tmp".into(),
            },
            resume: None,
            mcp: goat2_engine_api::McpEndpoint {
                url: "http://127.0.0.1:1/mcp".into(),
                bearer_token: "tok".into(),
            },
            host_generation: 1,
            process_generation: 1,
            instructions: None,
            instance: None,
            external_mcp_servers: Vec::new(),
            native_subagent_limit: None,
            skills: Default::default(),
        };
        spec.skills.set_safe_env("GOAT_SCREEN_CODE_SKILL", "on");
        spec.skills.set_safe_env("GOAT_BROWSER_TOOLS", "on");
        spec.skills
            .runtime_env
            .insert("GOAT_CUA_LEASE_AUTHORIZATION".into(), "secret".into());

        let launch = launch_for(&flavor, &spec).unwrap();
        let env: std::collections::BTreeMap<String, String> = launch
            .env_set
            .into_iter()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.to_string_lossy().into_owned(),
                )
            })
            .collect();
        assert_eq!(
            env.get("GOAT_SCREEN_CODE_SKILL").map(String::as_str),
            Some("on")
        );
        assert_eq!(
            env.get("GOAT_BROWSER_TOOLS").map(String::as_str),
            Some("on")
        );
        assert!(!env.contains_key("GOAT_CUA_LEASE_AUTHORIZATION"));
    }

    #[test]
    fn collect_skill_read_roots_dedups_and_covers_skill_paths() {
        let root = std::env::temp_dir().join(format!("acp-skill-roots-{}", launch_nonce()));
        let builtin_dir = root.join("builtin-skills");
        let sc_dir = builtin_dir.join("screen-code");
        let refs_dir = sc_dir.join("references");
        let custom_dir = root.join("custom-browser");
        let extra_dir = root.join("user-skills");
        let missing_dir = root.join("does-not-exist");
        std::fs::create_dir_all(&refs_dir).unwrap();
        std::fs::create_dir_all(&custom_dir).unwrap();
        std::fs::create_dir_all(&extra_dir).unwrap();
        let sc_path = sc_dir.join("SKILL.md");
        let browser_path = custom_dir.join("SKILL.md");
        std::fs::write(&sc_path, "# screen-code").unwrap();
        std::fs::write(&browser_path, "# browser").unwrap();

        let skills = goat2_engine_api::SessionSkills {
            skill_dirs: vec![
                builtin_dir.clone(),
                missing_dir,
                builtin_dir.clone(),
                extra_dir.clone(),
            ],
            screen_code_skill_path: Some(sc_path),
            browser_skill_path: Some(browser_path),
            ..Default::default()
        };

        let roots = collect_skill_read_roots(&skills);
        // `sc_dir` is already covered by `builtin_dir`, while `custom_dir` is added because it
        // was outside `skill_dirs`.
        assert_eq!(roots, vec![builtin_dir, extra_dir, custom_dir]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn acp_skill_read_roots_allow_builtin_reference_reads_and_keep_writes_confined() {
        let root = std::env::temp_dir().join(format!("acp-skill-read-{}", launch_nonce()));
        let ws = root.join("workspace");
        let builtin_dir = root.join("data/builtin-skills");
        let sc_dir = builtin_dir.join("screen-code");
        let refs_dir = sc_dir.join("references");
        let outside_dir = root.join("outside");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&refs_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let skill_md = sc_dir.join("SKILL.md");
        let errors_md = refs_dir.join("errors.md");
        let secret_txt = outside_dir.join("secret.txt");
        std::fs::write(&skill_md, "# screen-code\n").unwrap();
        std::fs::write(&errors_md, "# errors\nrecoverable\n").unwrap();
        std::fs::write(&secret_txt, "top-secret").unwrap();

        let skills = goat2_engine_api::SessionSkills {
            skill_dirs: vec![builtin_dir.clone()],
            screen_code_skill_path: Some(skill_md.clone()),
            ..Default::default()
        };
        let skill_read_roots = collect_skill_read_roots(&skills);
        let readable_roots = readable_roots_for_client_read(&[], &skill_read_roots);

        let flavor = crate::agents::antigravity::Antigravity::default();
        let cwd_str = ws.to_string_lossy().into_owned();

        // Reading `<dataDir>/builtin-skills/screen-code/references/errors.md` succeeds.
        let read_ref = flavor
            .read_text_file(
                &json!({ "sessionId": "s1", "path": errors_md.to_string_lossy() }),
                Some(&cwd_str),
                &[],
                &readable_roots,
            )
            .expect("antigravity serves fs/read_text_file");
        assert_eq!(
            read_ref.response.expect("reference file readable")["content"],
            "# errors\nrecoverable\n"
        );

        // Reading outside `cwd` and `skill_read_roots` (including `../` traversal) is rejected.
        let read_outside = flavor
            .read_text_file(
                &json!({ "sessionId": "s1", "path": secret_txt.to_string_lossy() }),
                Some(&cwd_str),
                &[],
                &readable_roots,
            )
            .expect("antigravity serves fs/read_text_file");
        assert!(read_outside.response.is_err(), "outside path must fail");

        let traversal = builtin_dir.join("../../outside/secret.txt");
        let read_traversal = flavor
            .read_text_file(
                &json!({ "sessionId": "s1", "path": traversal.to_string_lossy() }),
                Some(&cwd_str),
                &[],
                &readable_roots,
            )
            .expect("antigravity serves fs/read_text_file");
        assert!(
            read_traversal.response.is_err(),
            "path traversal out of skill root must fail"
        );

        // Write confinement stays intact: `AutoAcceptEdits` with empty `extra_roots` must NOT
        // auto-allow edits to `<dataDir>/builtin-skills/screen-code/SKILL.md`.
        let policy = RuntimePolicy {
            runtime_mode: goat2_contracts::RuntimeMode::AutoAcceptEdits,
            cwd: Some(cwd_str),
            extra_roots: Vec::new(),
        };
        let edit_skill = json!({
            "kind": "edit",
            "rawInput": { "path": skill_md.to_string_lossy() }
        });
        assert_eq!(
            crate::policy::permission_disposition(&policy, &edit_skill),
            Disposition::Ask
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// T3Code #48738: added workspace folders (`policy.extra_roots`) are readable by Antigravity
    /// through `fs/read_text_file`, while paths outside `cwd` + `extra_roots` and `..` traversals
    /// remain rejected.
    #[test]
    fn acp_extra_roots_allow_added_workspace_folder_reads_and_keep_outside_rejected() {
        let root = std::env::temp_dir().join(format!("acp-extra-roots-{}", launch_nonce()));
        let ws = root.join("workspace");
        let extra = root.join("added-repo");
        let outside = root.join("outside");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&extra).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let extra_file = extra.join("lib.rs");
        let secret_file = outside.join("secret.txt");
        std::fs::write(&extra_file, "pub fn ok() {}\n").unwrap();
        std::fs::write(&secret_file, "nope").unwrap();

        let flavor = crate::agents::antigravity::Antigravity::default();
        let cwd_str = ws.to_string_lossy().into_owned();

        // Without extra_roots, the added folder is rejected.
        let denied = flavor
            .read_text_file(
                &json!({ "sessionId": "s1", "path": extra_file.to_string_lossy() }),
                Some(&cwd_str),
                &[],
                &[],
            )
            .expect("antigravity serves fs/read_text_file");
        assert!(denied.response.is_err(), "ungranted extra folder must fail");

        // With extra_roots, the added folder is readable.
        let allowed = flavor
            .read_text_file(
                &json!({ "sessionId": "s1", "path": extra_file.to_string_lossy() }),
                Some(&cwd_str),
                std::slice::from_ref(&extra),
                &[],
            )
            .expect("antigravity serves fs/read_text_file");
        assert_eq!(
            allowed.response.expect("extra root file readable")["content"],
            "pub fn ok() {}\n"
        );

        // Traversal out of extra_roots is still rejected.
        let escaped = extra.join("../outside/secret.txt");
        let rejected = flavor
            .read_text_file(
                &json!({ "sessionId": "s1", "path": escaped.to_string_lossy() }),
                Some(&cwd_str),
                std::slice::from_ref(&extra),
                &[],
            )
            .expect("antigravity serves fs/read_text_file");
        assert!(
            rejected.response.is_err(),
            "traversal outside extra root must fail"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn handshake_error_with_exit_surfaces_pre_init_exit_status() {
        let err = handshake_error_with_exit(
            "initialize",
            agent_client_protocol::Error::internal_error(),
            "fatal: config broken",
            Some("exit status: 42"),
            &[],
        );
        let msg = err.to_string();
        assert!(
            msg.contains("agent exited before initialize completed (exit status: 42)"),
            "{msg}"
        );
        assert!(msg.contains("fatal: config broken"), "{msg}");
    }
}

#[cfg(test)]
mod protocol_v2_tests {
    use super::*;

    #[test]
    fn provider_catalog_event_preserves_session_instance_epoch_and_empty_updates() {
        let instance = goat2_contracts::ProviderInstanceId::new("acp-one");
        let event = provider_catalog_event(
            &instance,
            "session-one",
            7,
            &[json!({"name":"$review"}), json!({"name":"compact"})],
        );
        let EngineEvent::ProviderCatalog {
            instance_id,
            session_id,
            config_epoch,
            slash_commands,
            skills,
        } = event
        else {
            panic!("wrong event")
        };
        assert_eq!(instance_id, instance);
        assert_eq!(session_id, "session-one");
        assert_eq!(config_epoch, 7);
        assert_eq!(slash_commands[0].name, "compact");
        assert_eq!(skills[0].path, "acp://skill/review");
        let EngineEvent::ProviderCatalog {
            slash_commands,
            skills,
            ..
        } = provider_catalog_event(&instance, "session-two", 7, &[])
        else {
            panic!("wrong event")
        };
        assert!(slash_commands.is_empty() && skills.is_empty());
    }

    /// Review R1 P3: an answer that fails before the writer's verdict leaves the prompt unknown
    /// unless the writer already said it was never written. With no verdict yet the writer may be
    /// mid-write (the agent may read the prompt), and a write that failed part way may have
    /// reached it: both are Unknown (`Failed`), never a decline that resends.
    #[test]
    fn a_prompt_whose_answer_fails_before_the_verdict_is_unknown_unless_never_written() {
        use crate::send_gate::Sent;
        use tokio::sync::oneshot::error::TryRecvError;
        assert!(failed_before_verdict(Ok(Sent::Written)).is_none());
        assert!(matches!(
            failed_before_verdict(Ok(Sent::Refused)),
            Some(PromptNotSent::Refused)
        ));
        assert!(matches!(
            failed_before_verdict(Err(TryRecvError::Closed)),
            Some(PromptNotSent::NotWritten)
        ));
        assert!(
            matches!(
                failed_before_verdict(Err(TryRecvError::Empty)),
                Some(PromptNotSent::Failed(_))
            ),
            "no verdict yet: the writer may be mid-write, so the turn is Unknown"
        );
        assert!(
            matches!(
                failed_before_verdict(Ok(Sent::WriteFailed)),
                Some(PromptNotSent::Failed(_))
            ),
            "a write that failed part way may have reached the agent"
        );
    }

    #[test]
    fn live_capabilities_are_unknown_until_initialize_answers() {
        let (shared, _rx) = test_shared();
        let session = AcpSession {
            shared: shared.clone(),
        };
        assert!(session.live_capabilities().is_none());
        shared.init.set(InitializeInfo::default()).unwrap();
        assert!(session.live_capabilities().is_some());
    }

    fn test_shared() -> (Arc<Shared>, mpsc::UnboundedReceiver<EngineEvent>) {
        let (events, rx) = mpsc::unbounded_channel();
        let session_id = OnceLock::new();
        session_id.set("sess-1".into()).unwrap();
        let shared = Arc::new(Shared {
            flavor: Arc::new(crate::agents::grok::Grok::default()),
            provider_instance_key: "test".into(),
            thread_id: "thread-1".into(),
            provider_instance_id: goat2_contracts::ProviderInstanceId::new("test"),
            provider_catalog_epoch: 0,
            events,
            state: Mutex::new(State::default()),
            wake_gate: Mutex::new(()),
            policy: Mutex::new(RuntimePolicy {
                runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                cwd: None,
                extra_roots: Vec::new(),
            }),
            session_id,
            init: OnceLock::new(),
            conn: OnceLock::new(),
            child: tokio::sync::Mutex::new(None),
            pgid: OnceLock::new(),
            killer: OnceLock::new(),
            transport_failure: Mutex::new(None),
            closing: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            teardown_done: watch::channel(false).0,
            loading_session: AtomicBool::new(false),
            any_turn_started: AtomicBool::new(true),
            exited: AtomicBool::new(false),
            timeouts: AcpTimeouts::default(),
            resolver: None,
            attachment_files: Mutex::new(Vec::new()),
            skill_read_roots: Vec::new(),
            shutdown_tx: Mutex::new(None),
            advertised: watch::channel(0).0,
            mcp_over_acp: OnceLock::new(),
            probe: false,
            suppress_instance_notifications: false,
            text_generation: false,
            url_auth: None,
            url_auth_waits: Mutex::new(Vec::new()),
            last_stderr: Mutex::new(String::new()),
            last_exit: Mutex::new(None),
            agent_env: AgentEnv::default(),
            terminals: None,
            execute_grants: Mutex::new(ExecuteGrants::default()),
            deferred_finalize: Duration::from_secs(3600),
            background_command_hold: BACKGROUND_COMMAND_HOLD,
            idle_turn_settlement: None,
            transcript_settlement: None,
            cwd: String::new(),
            program: PathBuf::new(),
            tool_redaction: Arc::new(crate::tool_redaction::ToolRedaction::new("", None)),
            extra_secrets: Vec::new(),
            launch_nonce: "test".into(),
            gated: Arc::default(),
            session_gate: None,
            send_refused: AtomicBool::new(false),
            program_status_check: None,
        });
        (shared, rx)
    }

    fn registry_shared() -> (Arc<Shared>, mpsc::UnboundedReceiver<EngineEvent>) {
        let (mut shared, rx) = test_shared();
        let shared_mut = Arc::get_mut(&mut shared).unwrap();
        shared_mut.flavor = Arc::new(crate::registry::RegistryAgentFlavor::new(
            "mock",
            crate::LaunchCommand::new("mock", Vec::<String>::new()),
            false,
        ));
        shared_mut
            .init
            .set(InitializeInfo {
                agent_name: Some("hermes-agent".into()),
                ..Default::default()
            })
            .unwrap();
        (shared, rx)
    }

    #[tokio::test]
    async fn registry_agents_settle_and_offer_post_settle_output() {
        for agy in [false, true] {
            let (mut shared, mut events) = if agy {
                test_shared()
            } else {
                registry_shared()
            };
            if agy {
                Arc::get_mut(&mut shared).unwrap().flavor =
                    Arc::new(crate::registry::RegistryAgentFlavor::new(
                        "mock",
                        crate::LaunchCommand::new("agy", Vec::<String>::new()),
                        true,
                    ));
                shared
                    .init
                    .set(InitializeInfo {
                        agent_name: Some("mock".into()),
                        ..Default::default()
                    })
                    .unwrap();
            }
            let mut turn = active_turn(1, "");
            turn.projector =
                TurnProjector::new("thread-1".into(), "acpRegistry", "sess-1", "turn-1", 0)
                    .with_flavor(Arc::clone(&shared.flavor), Vec::new());
            shared.state.lock().unwrap().turn = Some(turn);
            shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"tool_call","toolCallId":"bg-1","title":"Terminal","kind":"execute","status":"pending","rawInput":{"command":"build"}}}));
            shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"tool_call_update","toolCallId":"bg-1","status":"completed","rawOutput":{"type":"BackgroundTaskStarted","task_id":"call-1-0"}}}));
            {
                let state = shared.state.lock().unwrap();
                assert!(
                    !deferred_work(&state, state.turn.as_ref().unwrap()),
                    "registry does not track this background payload"
                );
            }
            while events.try_recv().is_ok() {}
            assert!(shared.settle("turn-1", 1, Ok(json!({"stopReason":"end_turn"}))));
            assert!(shared.state.lock().unwrap().turn.is_none());
            let finished: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
            assert!(
                finished
                    .iter()
                    .any(|e| matches!(e, EngineEvent::TurnFinished { .. }))
            );
            shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"background result"}}}));
            assert!(matches!(
                events.try_recv(),
                Ok(EngineEvent::ContinuationRequested { .. })
            ));
            shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":" more"}}}));
            assert!(events.try_recv().is_err(), "one offer for streamed result");
        }
    }

    /// ACP `usage_update.size` is the session's context window: the next usage snapshot carries
    /// it as `max_tokens`, ahead of the model table; without one the selected model's documented
    /// window fills it in.
    #[test]
    fn usage_update_size_becomes_the_snapshots_max_tokens() {
        let usage = |used: u64| -> ThreadTokenUsageSnapshot {
            serde_json::from_value(json!({ "usedTokens": used })).unwrap()
        };
        let (shared, _events) = test_shared();
        shared.state.lock().unwrap().model_selection = Some(ModelSelection {
            instance_id: "antigravity".into(),
            model: "gemini-4-hydrogen".into(),
            options: None,
        });
        shared.state.lock().unwrap().turn = Some(active_turn(1, "go"));
        let mut out = Vec::new();
        shared.state.lock().unwrap().emit_turn_token_usage(
            "turn-1",
            Some(usage(150_000)),
            &mut out,
        );
        let Some(EngineEvent::TokenUsage { usage: first, .. }) = out.pop() else {
            panic!("expected TokenUsage");
        };
        assert_eq!(first.max_tokens, Some(1_048_576), "the model's window");

        let mut turn = active_turn(1, "again");
        turn.turn_id = "turn-2".into();
        shared.state.lock().unwrap().turn = Some(turn);
        shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"usage_update","used":150_000,"size":400_000}}));
        let mut out = Vec::new();
        shared.state.lock().unwrap().emit_turn_token_usage(
            "turn-2",
            Some(usage(160_000)),
            &mut out,
        );
        let Some(EngineEvent::TokenUsage { usage: second, .. }) = out.pop() else {
            panic!("expected TokenUsage");
        };
        assert_eq!(
            second.max_tokens,
            Some(400_000),
            "the agent's own size wins"
        );
    }

    #[tokio::test]
    async fn registry_quiet_window_ignores_non_wake_for_finalization() {
        let (shared, mut events) = registry_shared();
        let mut turn = active_turn(1, "");
        turn.prompt_settled = Some(Ok(json!({"stopReason":"end_turn"})));
        shared.state.lock().unwrap().turn = Some(turn);
        shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"usage_update","used":1,"size":100}}));
        assert!(
            shared.state.lock().unwrap().turn.is_some(),
            "usage must not finalize"
        );
        shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"late"}}}));
        let collected: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
        assert!(
            collected
                .iter()
                .any(|e| matches!(e, EngineEvent::TextDelta { text, .. } if text == "late"))
        );
        assert!(
            !collected
                .iter()
                .any(|e| matches!(e, EngineEvent::ContinuationRequested { .. }))
        );
    }

    #[test]
    fn registry_wake_reoffers_only_after_long_quiet_and_is_capped() {
        let (shared, mut events) = registry_shared();
        let frame = |text| json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}});
        let age = |seconds| {
            shared
                .state
                .lock()
                .unwrap()
                .wake
                .as_mut()
                .unwrap()
                .last_generic_frame =
                Some(std::time::Instant::now() - Duration::from_secs(seconds));
        };
        shared.on_session_update(&frame("first"));
        let EngineEvent::ContinuationRequested { key: mut last, .. } = events.try_recv().unwrap()
        else {
            panic!("first offer")
        };
        for seconds in [3, 10, 3, 10] {
            age(seconds);
            shared.on_session_update(&frame("slow chunk"));
            assert!(
                events.try_recv().is_err(),
                "slow chunk must not replace offer"
            );
        }
        for _ in 0..2 {
            age(31);
            shared.on_session_update(&frame("new cycle"));
            let EngineEvent::ContinuationRequested { key, .. } =
                events.try_recv().expect("replacement")
            else {
                panic!("replacement")
            };
            assert_ne!(key, last);
            last = key;
        }
        age(31);
        shared.on_session_update(&frame("after cap"));
        assert!(events.try_recv().is_err(), "replacement cap");
        let frames = shared
            .state
            .lock()
            .unwrap()
            .wake
            .take()
            .unwrap()
            .buffer
            .into_frames();
        assert_eq!(frames.len(), 8, "all admitted results remain buffered");
    }

    #[test]
    fn unrelated_flavor_does_not_offer_generic_wake() {
        let (mut shared, mut events) = test_shared();
        Arc::get_mut(&mut shared).unwrap().flavor = Arc::new(crate::agents::fx::Fx::default());
        shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ordinary"}}}));
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn copilot_does_not_offer_generic_wake() {
        let (mut shared, mut events) = registry_shared();
        Arc::get_mut(&mut shared).unwrap().flavor =
            Arc::new(crate::registry::RegistryAgentFlavor::new(
                "github-copilot-cli",
                crate::LaunchCommand::new("mock", Vec::<String>::new()),
                false,
            ));
        shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ordinary"}}}));
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn stale_debounce_does_not_finalize_after_a_live_frame() {
        let (shared, mut events) = test_shared();
        let mut turn = active_turn(1, "");
        turn.continuation = true;
        turn.prompt_settled = Some(Ok(json!({"stopReason":"end_turn"})));
        turn.finalize_generation = 1;
        shared.state.lock().unwrap().turn = Some(turn);
        // The timer already validated generation 1. A live frame wins before it finalizes.
        shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"late"}}}));
        shared.rearm_deferred_finalize();
        assert!(!shared.finalize_deferred("turn-1", 1, 1, Ok(json!({"stopReason":"end_turn"}))));
        assert!(shared.state.lock().unwrap().turn.is_some());
        assert!(
            std::iter::from_fn(|| events.try_recv().ok())
                .any(|e| matches!(e, EngineEvent::TextDelta { text, .. } if text == "late"))
        );
    }

    #[test]
    fn quarantine_keeps_child_session_progress() {
        let (shared, mut events) = test_shared();
        shared.state.lock().unwrap().turn = Some(active_turn(1, ""));
        shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"tool_call","toolCallId":"spawn-1","title":"Task","status":"pending","rawInput":{"prompt":"count","description":"Counter"}}}));
        shared.on_session_update(&json!({"sessionId":"sess-1","update":{"sessionUpdate":"tool_call_update","toolCallId":"spawn-1","status":"completed","rawOutput":{"text":"Subagent started in background.\nsubagent_id: 11111111-2222-3333-4444-555555555555"}}}));
        while events.try_recv().is_ok() {}
        shared.state.lock().unwrap().stopped_wake_quarantine = true;
        shared.on_session_update(&json!({"sessionId":"11111111-2222-3333-4444-555555555555","_meta":{"promptId":"task-completed-child"},"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"child progress"}}}));
        assert!(std::iter::from_fn(|| events.try_recv().ok()).any(|e| matches!(e, EngineEvent::SubagentUpdate { progress: Some(text), .. } if text.contains("child progress"))));
    }

    #[test]
    fn streamed_wake_chunks_do_not_replace_offer_until_a_new_wake() {
        let (shared, mut events) = test_shared();
        let frame = |text: &str, wake: bool| {
            let mut value = json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}});
            if wake {
                value["_meta"] = json!({"promptId":"task-completed-task"});
            }
            value
        };
        shared.on_session_update(&frame("first", true));
        let EngineEvent::ContinuationRequested { key: old, .. } = events.try_recv().unwrap() else {
            panic!("first offer")
        };
        for text in [" second", " third", " fourth"] {
            shared.on_session_update(&frame(text, false));
        }
        assert!(
            events.try_recv().is_err(),
            "streamed chunks must not re-offer"
        );
        shared.on_session_update(&frame("next wake", true));
        let EngineEvent::ContinuationRequested { key: new, .. } = events.try_recv().unwrap() else {
            panic!("replacement offer")
        };
        assert_ne!(old, new);
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn new_wake_reoffers_when_result_buffer_is_full() {
        let (shared, mut events) = test_shared();
        let frame = |text: &str, wake: bool| {
            let mut value = json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}});
            if wake {
                value["_meta"] = json!({"promptId":"task-completed-task"});
            }
            value
        };
        shared.on_session_update(&frame("first", true));
        let EngineEvent::ContinuationRequested { key: old, .. } = events.try_recv().unwrap() else {
            panic!("first offer")
        };
        for _ in 0..127 {
            shared.on_session_update(&frame("chunk", false));
        }
        assert!(events.try_recv().is_err());
        shared.on_session_update(&frame("new wake", true));
        let EngineEvent::ContinuationRequested { key: new, .. } = events
            .try_recv()
            .expect("full buffer must not suppress the replacement offer")
        else {
            panic!("replacement offer")
        };
        assert_ne!(old, new);
        let wake = shared.state.lock().unwrap().wake.take().unwrap();
        let frames = wake.buffer.into_frames();
        assert_eq!(frames.len(), 128);
        assert_eq!(
            frames[0]
                .pointer("/update/content/text")
                .and_then(Value::as_str),
            Some("first")
        );
    }

    fn active_turn(protocol_version: u64, prompt: &str) -> ActiveTurn {
        let init = InitializeInfo {
            protocol_version,
            ..Default::default()
        };
        let blocks = vec![ContentBlock::Text(TextContent::new(prompt))];
        let (settled_tx, _) = watch::channel(false);
        ActiveTurn {
            turn_id: "turn-1".into(),
            continuation: false,
            projector: TurnProjector::new("thread-1".into(), "grok", "sess-1", "turn-1", 0),
            prompt_seq: 1,
            interrupted: false,
            settled_tx,
            work_accepted: false,
            prompt_settled: None,
            finalize_generation: 0,
            last_deferred_update: std::time::Instant::now(),
            background_hold_armed: false,
            preserve_runtime: false,
            outgoing_prompt: outgoing_v2_prompt(Some(&init), &blocks),
            consumed_prompt_message_id: None,
            consumed_prompt_without_id: false,
            schedule_tool_calls: HashSet::new(),
            schedule_settle_ready: false,
            background_command_tasks: HashSet::new(),
            unnamed_background_command_tasks: HashSet::new(),
            processed_task_kills: HashSet::new(),
            background_only_deferral: false,
            idle_generation: 0,
            idle_timer: None,
            transcript_baseline: None,
            transcript_settle_armed: false,
            transcript_generation: 0,
            transcript_timer: None,
            token_usage_emitted: false,
            pending_token_usage: None,
            prompt_abort: None,
            steered_inputs: Vec::new(),
            permission_decline: None,
        }
    }

    #[test]
    fn protocol_version_above_offered_is_rejected() {
        for ok in [1, 2] {
            let init = InitializeInfo {
                protocol_version: ok,
                ..Default::default()
            };
            assert!(
                unsupported_protocol_version(&init).is_none(),
                "version {ok}"
            );
        }
        for bad in [3, 99] {
            let init = InitializeInfo {
                protocol_version: bad,
                ..Default::default()
            };
            let msg = unsupported_protocol_version(&init).expect("must reject");
            assert!(
                msg.contains(&format!("unsupported ACP protocol version {bad}")),
                "{msg}"
            );
        }
    }

    #[test]
    fn v2_echoed_prompt_is_consumed_and_v1_is_untouched() {
        // v1 never tracks or drops echoed prompts.
        let mut v1 = active_turn(1, "hello");
        assert!(!v1.consumes_echoed_prompt(
            "user_message",
            &json!({"sessionUpdate": "user_message", "messageId": "m1", "content": [{"type": "text", "text": "hello"}]}),
        ));
        assert!(!v1.consumes_echoed_prompt(
            "user_message_chunk",
            &json!({"sessionUpdate": "user_message_chunk", "messageId": "m1", "content": {"type": "text", "text": "hello"}}),
        ));

        // v2 correlates full `user_message` echo by content and drops matching `messageId` chunks,
        // while keeping chunks with other messageIds or no messageId.
        let mut v2 = active_turn(2, "hello");
        assert!(v2.consumes_echoed_prompt(
            "user_message",
            &json!({"sessionUpdate": "user_message", "messageId": "m1", "content": [{"type": "text", "text": "hello"}]}),
        ));
        assert!(v2.consumes_echoed_prompt(
            "user_message_chunk",
            &json!({"sessionUpdate": "user_message_chunk", "messageId": "m1", "content": {"type": "text", "text": "hello"}}),
        ));
        assert!(!v2.consumes_echoed_prompt(
            "user_message_chunk",
            &json!({"sessionUpdate": "user_message_chunk", "messageId": "m2", "content": {"type": "text", "text": "hello"}}),
        ));
        assert!(!v2.consumes_echoed_prompt(
            "user_message_chunk",
            &json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "injected"}}),
        ));

        // Single-block echo without messageId is dropped once, never swallowing later updates.
        let mut no_id = active_turn(2, "ping");
        assert!(no_id.consumes_echoed_prompt(
            "user_message_chunk",
            &json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "ping"}}),
        ));
        assert!(!no_id.consumes_echoed_prompt(
            "user_message_chunk",
            &json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "ping"}}),
        ));

        // Steering resets tracking for the new prompt.
        let init = InitializeInfo {
            protocol_version: 2,
            ..Default::default()
        };
        v2.set_outgoing_prompt(outgoing_v2_prompt(
            Some(&init),
            &[ContentBlock::Text(TextContent::new("steer text"))],
        ));
        assert!(!v2.consumes_echoed_prompt(
            "user_message_chunk",
            &json!({"sessionUpdate": "user_message_chunk", "messageId": "m1", "content": {"type": "text", "text": "hello"}}),
        ));
        assert!(v2.consumes_echoed_prompt(
            "user_message",
            &json!({"sessionUpdate": "user_message", "messageId": "m3", "content": [{"type": "text", "text": "steer text"}]}),
        ));
    }

    #[test]
    fn acp_tool_fallback_hint_appends_only_when_mcp_and_orchestration_are_active() {
        let orchestration = "## GOAT orchestration\n\nFind GOAT paths with `goat_describe`.";
        let (append, preamble) =
            with_acp_tool_fallback(Some(orchestration.into()), None, true, true);
        let text = append.expect("append");
        assert!(text.contains(
            "With tool search (Grok), `search_tool` finds `goat_describe` and `goat_call`."
        ));
        assert!(text.contains("acp-mcp-call"));
        assert!(preamble.is_none());

        // When `$GOAT_ACP_MCP_CALL` is unavailable (no standalone bridge), include only the Grok
        // `search_tool` hint so agents are never told to run an unset env var.
        let (search_only, _) =
            with_acp_tool_fallback(Some(orchestration.into()), None, true, false);
        let search_only = search_only.expect("search_only");
        assert!(search_only.contains(GOAT_ACP_SEARCH_TOOL_HINT));
        assert!(!search_only.contains("acp-mcp-call"));

        // Omitted when MCP is inactive.
        assert_eq!(
            with_acp_tool_fallback(Some(orchestration.into()), None, false, true),
            (Some(orchestration.into()), None)
        );

        // Deduplicated when already present in append or preamble.
        assert_eq!(
            with_acp_tool_fallback(Some(text.clone()), None, true, true),
            (Some(text.clone()), None)
        );
        assert_eq!(
            with_acp_tool_fallback(
                Some(orchestration.into()),
                Some("Already uses search_tool".into()),
                true,
                true
            ),
            (
                Some(orchestration.into()),
                Some("Already uses search_tool".into())
            )
        );

        // Custom / empty instructions without GOAT orchestration stay untouched.
        assert_eq!(
            with_acp_tool_fallback(Some("Custom rules".into()), None, true, true),
            (Some("Custom rules".into()), None)
        );
        assert_eq!(with_acp_tool_fallback(None, None, true, true), (None, None));
    }

    #[test]
    fn startup_metadata_updates_allow_usage_and_session_info_during_session_load() {
        let allowed = [
            "current_mode_update",
            "config_option_update",
            "available_commands_update",
            "usage_update",
            "session_info_update",
        ];
        for kind in allowed {
            let params = json!({
                "sessionId": "s-1",
                "update": { "sessionUpdate": kind },
            });
            assert!(
                is_startup_metadata_update(&params),
                "{kind} must be classified as a startup metadata update"
            );
            assert!(
                !should_drop_session_update(&params, true),
                "{kind} must pass through during session/load (pre_turn = true)"
            );
            assert!(
                !should_drop_session_update(&params, false),
                "{kind} must pass through during active turns"
            );
        }

        // Explicit replay flags still suppress updates even for metadata kinds.
        for replay in [
            json!({
                "sessionId": "s-1",
                "_meta": { "isReplay": true },
                "update": { "sessionUpdate": "usage_update" },
            }),
            json!({
                "sessionId": "s-1",
                "update": { "sessionUpdate": "session_info_update", "isReplay": true },
            }),
            json!({
                "sessionId": "s-1",
                "update": { "sessionUpdate": "usage_update", "_meta": { "isReplay": true } },
            }),
        ] {
            assert!(
                should_drop_session_update(&replay, true),
                "explicit replay metadata frame must be dropped during session/load: {replay}"
            );
            assert!(
                should_drop_session_update(&replay, false),
                "explicit replay metadata frame must be dropped mid-turn: {replay}"
            );
        }

        // Non-metadata replay frames remain dropped during session/load and allowed during active turns.
        let non_metadata = [
            "agent_message_chunk",
            "agent_message",
            "agent_thought_chunk",
            "user_message_chunk",
            "tool_call",
            "tool_call_update",
            "plan",
            "notice",
        ];
        for kind in non_metadata {
            let params = json!({
                "sessionId": "s-1",
                "update": { "sessionUpdate": kind },
            });
            assert!(
                !is_startup_metadata_update(&params),
                "{kind} must not be classified as startup metadata"
            );
            assert!(
                should_drop_session_update(&params, true),
                "{kind} must be dropped during session/load (pre_turn = true)"
            );
            assert!(
                !should_drop_session_update(&params, false),
                "{kind} must be allowed once a live turn starts"
            );
        }

        // Malformed frames without update/sessionUpdate are not startup metadata.
        for malformed in [
            json!({}),
            json!({ "sessionId": "s-1" }),
            json!({ "sessionId": "s-1", "update": {} }),
            json!({ "sessionId": "s-1", "update": { "sessionUpdate": 123 } }),
        ] {
            assert!(!is_startup_metadata_update(&malformed));
            assert!(should_drop_session_update(&malformed, true));
        }
    }

    #[test]
    fn fast_done_is_blocked_while_native_schedule_tool_is_active() {
        let policy = TranscriptSettlementPolicy {
            settle_delay: Duration::from_millis(20),
            poll_interval: Duration::from_millis(20),
            ceiling: Duration::from_millis(80),
        };
        let state = State::default();
        let mut turn = active_turn(1, "remind me");
        turn.transcript_baseline = Some(Default::default());
        turn.transcript_settle_armed = true;

        assert_eq!(
            can_fast_settle_from_transcript(Some(policy), &state, &turn),
            Some(policy)
        );

        turn.schedule_tool_calls.insert("sched-1".into());
        assert_eq!(
            can_fast_settle_from_transcript(Some(policy), &state, &turn),
            None,
            "fast DONE must not preempt a turn holding a native schedule tool"
        );

        turn.schedule_tool_calls.remove("sched-1");
        assert_eq!(
            can_fast_settle_from_transcript(Some(policy), &state, &turn),
            Some(policy)
        );
    }

    #[test]
    fn token_usage_cumulative_fields_never_regress_on_truncated_tail() {
        let mut state = State::default();

        // Turn 1: full transcript totals before hitting the 8 MiB tail window.
        let mut turn1 = active_turn(1, "turn 1");
        turn1.pending_token_usage = Some(ThreadTokenUsageSnapshot {
            used_tokens: 1_200,
            total_processed_tokens: Some(12_000),
            max_tokens: None,
            input_tokens: Some(9_000),
            cached_input_tokens: Some(4_000),
            output_tokens: Some(3_000),
            reasoning_output_tokens: Some(600),
            last_used_tokens: Some(1_200),
            last_input_tokens: Some(1_000),
            last_cached_input_tokens: Some(500),
            last_output_tokens: Some(200),
            last_reasoning_output_tokens: Some(80),
            tool_uses: None,
            duration_ms: None,
            auto_compact_threshold: None,
            compacts_automatically: None,
            cost: None,
        });
        state.turn = Some(turn1);
        let mut out1 = Vec::new();
        state.emit_turn_token_usage("turn-1", None, &mut out1);
        assert_eq!(out1.len(), 1);

        // Turn 2: transcript exceeded 8 MiB so older steps fell out of the tail window, yielding
        // smaller cumulative totals and omitting reasoning_output_tokens altogether.
        let mut turn2 = active_turn(1, "turn 2");
        turn2.turn_id = "turn-2".into();
        turn2.pending_token_usage = Some(ThreadTokenUsageSnapshot {
            used_tokens: 450,
            total_processed_tokens: Some(5_000),
            max_tokens: None,
            input_tokens: Some(3_800),
            cached_input_tokens: Some(1_200),
            output_tokens: Some(1_200),
            reasoning_output_tokens: None,
            last_used_tokens: Some(450),
            last_input_tokens: Some(350),
            last_cached_input_tokens: Some(150),
            last_output_tokens: Some(100),
            last_reasoning_output_tokens: None,
            tool_uses: None,
            duration_ms: None,
            auto_compact_threshold: None,
            compacts_automatically: None,
            cost: None,
        });
        state.turn = Some(turn2);
        let mut out2 = Vec::new();
        state.emit_turn_token_usage("turn-2", None, &mut out2);
        let EngineEvent::TokenUsage { usage, .. } = out2.pop().expect("token usage emitted") else {
            panic!("expected TokenUsage event");
        };
        // Context-fill gauge (`used_tokens`) reflects the latest step (can drop after compaction),
        // while cumulative fields stay at their monotonic high-water marks.
        assert_eq!(usage.used_tokens, 450);
        assert_eq!(usage.total_processed_tokens, Some(12_000));
        assert_eq!(usage.input_tokens, Some(9_000));
        assert_eq!(usage.cached_input_tokens, Some(4_000));
        assert_eq!(usage.output_tokens, Some(3_000));
        assert_eq!(usage.reasoning_output_tokens, Some(600));
        // `last_*` fields preserve the latest step's actual values.
        assert_eq!(usage.last_used_tokens, Some(450));
        assert_eq!(usage.last_input_tokens, Some(350));
        assert_eq!(usage.last_cached_input_tokens, Some(150));
        assert_eq!(usage.last_output_tokens, Some(100));
        assert_eq!(usage.last_reasoning_output_tokens, None);

        // Turn 3: cumulative totals exceed the previous floor and advance cleanly.
        let mut turn3 = active_turn(1, "turn 3");
        turn3.turn_id = "turn-3".into();
        let override_usage = ThreadTokenUsageSnapshot {
            used_tokens: 1_500,
            total_processed_tokens: Some(15_000),
            max_tokens: None,
            input_tokens: Some(11_000),
            cached_input_tokens: Some(5_000),
            output_tokens: Some(4_000),
            reasoning_output_tokens: Some(900),
            last_used_tokens: Some(1_500),
            last_input_tokens: Some(1_200),
            last_cached_input_tokens: Some(700),
            last_output_tokens: Some(300),
            last_reasoning_output_tokens: Some(90),
            tool_uses: None,
            duration_ms: None,
            auto_compact_threshold: None,
            compacts_automatically: None,
            cost: None,
        };
        state.turn = Some(turn3);
        let mut out3 = Vec::new();
        state.emit_turn_token_usage("turn-3", Some(override_usage), &mut out3);
        let EngineEvent::TokenUsage { usage, .. } = out3.pop().expect("token usage emitted") else {
            panic!("expected TokenUsage event");
        };
        assert_eq!(usage.used_tokens, 1_500);
        assert_eq!(usage.total_processed_tokens, Some(15_000));
        assert_eq!(usage.input_tokens, Some(11_000));
        assert_eq!(usage.cached_input_tokens, Some(5_000));
        assert_eq!(usage.output_tokens, Some(4_000));
        assert_eq!(usage.reasoning_output_tokens, Some(900));
        assert_eq!(usage.last_used_tokens, Some(1_500));
        assert_eq!(usage.last_reasoning_output_tokens, Some(90));
    }

    /// T3Code #49409: unexpected runtime exit releases held tools, clears background command
    /// trackers, and interrupts carryover subagents cleanly before TurnFinished and Exited.
    #[test]
    fn on_exit_clears_background_trackers_and_releases_held_tools() {
        let (shared, mut rx) = registry_shared();
        {
            let mut state = shared.state.lock().expect("state");
            state
                .subagents
                .configure(ThreadId::new("thread-1"), "acpRegistry", "test");
            state.subagents.set_session("sess-1");
            let mut turn = active_turn(1, "run work");
            turn.background_command_tasks.insert("sess-1/task-1".into());
            turn.unnamed_background_command_tasks
                .insert("tool-unnamed".into());
            turn.schedule_tool_calls.insert("sched-1".into());
            turn.projector.apply(
                &json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "bg-1",
                    "kind": "execute",
                    "status": "in_progress",
                    "title": "cargo test"
                }),
                &mut Vec::new(),
            );
            state.turn = Some(turn);
        }
        shared.on_exit("the agent exited (exit status: 9)".into());
        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        assert!(events.iter().any(|ev| matches!(
            ev,
            EngineEvent::ItemCompleted { item, .. }
                if item.status == TurnItemStatus::Failed
        )));
        assert!(events.iter().any(|ev| matches!(
            ev,
            EngineEvent::TurnFinished {
                outcome: TurnOutcome::Failed { reason },
                ..
            } if reason.contains("exit status: 9")
        )));
        assert!(events.iter().any(|ev| matches!(
            ev,
            EngineEvent::Exited { reason } if reason.contains("exit status: 9")
        )));
        assert!(shared.state.lock().expect("state").turn.is_none());
    }

    /// T3Code #49409: settled-turn Stop (`!preserve`) clears background trackers and interrupts
    /// carryover subagents from earlier turns.
    #[tokio::test]
    async fn settled_turn_interrupt_clears_background_work_and_carryover_subagents() {
        let (shared, mut rx) = registry_shared();
        {
            let mut state = shared.state.lock().expect("state");
            state
                .subagents
                .configure(ThreadId::new("thread-1"), "acpRegistry", "test");
            state.subagents.set_session("sess-1");
            // Create a carryover subagent owned by an earlier completed turn-0.
            let mut prev_projector = TurnProjector::new(
                ThreadId::new("thread-1"),
                "acpRegistry",
                "sess-1",
                "turn-0",
                0,
            );
            let mut prev_out = Vec::new();
            let flavor = crate::registry::RegistryAgentFlavor::new(
                "claude-acp",
                crate::LaunchCommand::new("claude-acp", Vec::<String>::new()),
                false,
            );
            {
                let mut turn0 = Some(crate::subagents::TurnRef {
                    turn_id: "turn-0",
                    projector: &mut prev_projector,
                });
                let spawn = json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "task-carry",
                    "name": "Agent",
                    "title": "Agent",
                    "kind": "other",
                    "status": "in_progress",
                    "rawInput": {"prompt": "background worker", "description": "Worker", "run_in_background": true}
                });
                state
                    .subagents
                    .root_tool(&flavor, true, &spawn, &mut turn0, &mut prev_out);
            }
            state
                .subagents
                .turn_settled(&flavor, "turn-0", true, false, &mut prev_out);
            assert!(
                state.subagents.blocks_turn("turn-0"),
                "carryover subagent should still be running"
            );

            // Now install turn-1 whose prompt already settled and is held open for background work.
            let mut turn1 = active_turn(1, "wait");
            turn1.turn_id = "turn-1".into();
            turn1.prompt_settled = Some(Ok(json!({"stopReason": "end_turn"})));
            turn1
                .background_command_tasks
                .insert("sess-1/task-2".into());
            turn1.schedule_tool_calls.insert("sched-2".into());
            state.turn = Some(turn1);
        }

        let session = AcpSession {
            shared: Arc::clone(&shared),
        };
        session
            .interrupt("turn-1")
            .await
            .expect("interrupt succeeds");

        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        assert!(
            events.iter().any(|ev| matches!(
                ev,
                EngineEvent::ItemCompleted { turn_id, item, .. }
                    if turn_id == "turn-0"
                        && item.status == TurnItemStatus::Interrupted
                        && matches!(item.body, TurnItemBody::Subagent { .. })
            )),
            "carryover subagent must be interrupted on settled-turn Stop: {events:?}"
        );
        assert!(
            events.iter().any(|ev| matches!(
                ev,
                EngineEvent::TurnFinished {
                    turn_id,
                    outcome: TurnOutcome::Interrupted
                } if turn_id == "turn-1"
            )),
            "settled turn must finish as Interrupted: {events:?}"
        );
        let state = shared.state.lock().expect("state");
        assert!(state.turn.is_none());
        assert!(!state.subagents.blocks_turn("turn-0"));
    }
}
