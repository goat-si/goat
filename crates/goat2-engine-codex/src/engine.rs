//! The Codex driver behind `goat2-engine-api`: one `codex app-server` process per thread.
//!
//! Behaviour is ported from GOAT v1 (goat origin/dev 916b5ccc) with path:line references:
//! the turn-start guard (`CodexTurnStartGuard.ts`), late turn/start answers
//! (`CodexAdapterV2.ts:6611-6640`), request handlers and session allowance
//! (`CodexAdapterV2.ts:1150-1170, 4851-5339`), turn settings (`CodexTurnStartParams.ts`), launch
//! (`codexLaunchArgs.ts`, `CodexClientIdentity.ts`) and exit (`CodexAppServerExit.ts`). The host
//! writes every log event from the values returned here and from [EngineEvent]s.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineSession, LaunchSpec,
    ProviderTarget, RequestAnswer, SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SessionSpec,
    SteerResult, SteerStatus, TerminalLaunch, TurnOutcome, TurnSettings, TurnStartResult,
};
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use crate::approvals::{self, AnsweredSecrets, SessionAllowance, WaitingCtx};
use crate::attachments::{self, AttachmentResolver};
use crate::contract::{
    EngineDriver, EngineItemLocator, EngineRef, EngineTurnRef, InputId, ItemId,
    ProviderRequestKind, RequestId, RequestKind, RequestOutcome, RuntimeMode, ThreadId, TurnItem,
    TurnItemBody, TurnItemStatus,
};
use crate::home_layout::{self, HomeLayout, Redactor};
use crate::items::{self, ItemContext};
use crate::process::{ChildProcess, Launch, group_rss_bytes_of};
use crate::protocol::client::{
    CODEX_ORIGINATOR, InitializeParams, ThreadOpenResponse, ThreadOptions, ThreadStatusWire,
    ThreadTurnsListParams, TurnInterruptParams, TurnStatusWire, TurnsListResponse, UserInput,
    turn_start_params, turn_steer_params,
};
use crate::protocol::server::{Notification, ServerRequest};
use crate::protocol::{INTERNAL_ERROR, RpcError, RpcId, methods};
use crate::runtime;
use crate::transport::{CallError, Connection, Inbound, Tap, TransportConfig};

/// The AuthRequired message when Codex refuses an instance's credentials on a turn.
const CREDENTIALS_REJECTED: &str = "Codex rejected this provider's credentials. Enter a new key or sign in again in provider settings.";
/// The failed-turn reason for refused credentials. Codex's own message is not passed on: an
/// upstream 401 can quote the key (OpenAI's "Incorrect API key provided: sk-..."), and the
/// reason is stored in the thread log.
const CREDENTIALS_REJECTED_REASON: &str =
    "Codex rejected this provider's credentials (unauthorized).";

/// A Codex diagnostic kept out of every reason (owner decision): Codex's raw stderr, with the
/// instance's private home and credentials scrubbed. goat.jsonl is append-only, so raw stderr
/// never goes there or to the UI; the host writes this to its local diagnostics log (never
/// synced) and the reason names it as "details: diag <id>".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexDiagnostic {
    /// Short id the reason names.
    pub id: String,
    /// The thread the diagnostic belongs to. Text generation without a thread
    /// (`TextGenerationRequest::thread_id` `None`) files under the provider instance id instead.
    pub thread_id: String,
    /// "start" or "exit".
    pub what: &'static str,
    pub text: String,
}

/// Where [CodexDiagnostic]s go (the host's diagnostics log); returns whether the record was
/// kept, and only a kept record is named in a reason.
pub type DiagnosticsSink = Arc<dyn Fn(CodexDiagnostic) -> bool + Send + Sync>;

/// Settings for every session a [CodexEngineFactory] starts.
#[derive(Clone)]
pub struct CodexEngineOptions {
    /// The codex binary (default `codex` on PATH).
    pub program: PathBuf,
    /// Extra launch arguments after v1's `app-server -c thread_unload_delay_secs=0`.
    pub extra_args: Vec<OsString>,
    /// Extra environment for the process (applied after v1's originator override).
    pub env_set: Vec<(OsString, OsString)>,
    /// Stop the process after this long without a run or pending request (PRD: 10 min).
    pub idle_timeout: Option<Duration>,
    /// v1 forces a kill 5 s after asking the process to stop.
    pub kill_grace: Duration,
    /// How long an explicit stop may take before the group is killed; also the wait for a
    /// stopped turn to end before a new start (v1 CodexTurnStartGuard.ts: 10 s).
    pub stop_grace: Duration,
    /// How long a steer waits for its turn's native start (v1 CodexTurnStartGuard.ts:207-219).
    pub steer_start_wait: Duration,
    /// Bound on the guard's thread/turns/list call (v1 CodexTurnStartGuard.ts:58-75: 5 s).
    pub guard_list_timeout: Duration,
    /// How long a run whose turn completed with the thread goal active stays open for the
    /// continuation turn Codex starts by itself (v1 CODEX_GOAL_CONTINUATION_GRACE,
    /// CodexAdapterV2.ts:360: 5 s).
    pub goal_continuation_grace: Duration,
    /// While a start waits for a turn Codex refused to take it into, Codex's thread status is read
    /// this often: a turn listed as running that no longer runs (a killed turn stays listed
    /// inProgress) must not hold the start forever.
    pub foreign_turn_recheck: Duration,
    /// Sees every frame (the session recorder uses it).
    pub tap: Option<Tap>,
    pub transport: TransportConfig,
    /// `clientInfo.version` sent in initialize.
    pub client_version: String,
    /// Finds an attachment's saved file (the host owns the thread folder). Without it every
    /// attachment is named unavailable in the text and an image declines the turn, as v1 does
    /// for an unresolvable attachment (CodexAdapterV2.ts:2639-2645).
    pub attachment_resolver: Option<AttachmentResolver>,
    /// How long a sign-in flow may take from start to end (v1 providerAuthFlow: 300 s).
    pub auth_timeout: Duration,
    /// Takes Codex's scrubbed stderr on an unexpected exit or a failed start. Without it the
    /// stderr is dropped (it never goes into a reason).
    pub diagnostics: Option<DiagnosticsSink>,
    /// SB-04: how often a running Codex background terminal is asked about again; the process
    /// counts as busy meanwhile.
    pub terminal_recheck: Duration,
    /// Require kernel post-connect socket ownership proof (child PID/pgid) before delivering an
    /// OAuth callback to Codex's loopback listener. Always `true` in production; tests using an
    /// in-process mock HTTP server may opt out explicitly.
    pub verify_callback_owner: bool,
    /// The host's policy for the skills of a workspace: Codex lists them whatever its own trust
    /// setting says. Without a policy no workspace is trusted.
    pub workspace_trust: Option<crate::WorkspaceTrust>,
}

impl Default for CodexEngineOptions {
    fn default() -> Self {
        Self {
            program: PathBuf::from("codex"),
            extra_args: Vec::new(),
            env_set: Vec::new(),
            idle_timeout: Some(Duration::from_secs(600)),
            kill_grace: Duration::from_secs(5),
            stop_grace: Duration::from_secs(10),
            steer_start_wait: Duration::from_secs(10),
            guard_list_timeout: Duration::from_secs(5),
            goal_continuation_grace: Duration::from_secs(5),
            foreign_turn_recheck: Duration::from_secs(10),
            tap: None,
            transport: TransportConfig::default(),
            client_version: env!("CARGO_PKG_VERSION").to_string(),
            attachment_resolver: None,
            auth_timeout: Duration::from_secs(300),
            diagnostics: None,
            terminal_recheck: terminal_watch::RECHECK,
            verify_callback_owner: true,
            workspace_trust: None,
        }
    }
}

mod account_files;
mod diagnostics;
mod events;
mod factory;
pub(crate) mod fence;
mod fork;
mod native_skills;
mod prewarm;
mod remove;
mod session;
mod skill_scope;
mod start;
pub(crate) use diagnostics::diagnostic_ref;
use diagnostics::{diagnostic_id, status_text};
use events::{
    GoalDelivery, active_turn_in_mismatch, provider_goal, redact_error, redact_event, redact_goal,
    retarget_turn, turn_scoped,
};
use factory::launch_for;
pub use factory::{CodexEngineFactory, config_overrides};
pub(crate) use factory::{base_launch, instance_layout, instance_options, materialize};
pub use session::{CodexSession, launch_generation, launch_settings_changed};
use session::{
    Command, SessionProgram, SpawnedProgram, UsageRouteState, launch_openai_base_url, read_goal,
    read_usage,
};
pub use start::extract_codex_native_code_mode;
use start::start_session;
#[cfg(test)]
use start::{
    collect_codex_skill_extra_roots, filter_external_mcp_servers, open_thread, open_thread_bot_api,
};

enum Internal {
    /// A `hooks/list` this session asked for after a hook approval failure or a trust write
    /// (engine/hook_trust.rs).
    HooksListed {
        result: Result<goat2_contracts::CodexHooksResult, EngineError>,
    },
    /// SB-04: the background terminal lists of one [terminal_watch::TerminalWatch::due] round.
    TerminalsListed {
        generation: u64,
        answers: Vec<(String, terminal_watch::Terminals)>,
    },
    PersistenceInterrupt {
        ticket: u64,
        turn_id: String,
        accepted: bool,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    GoalRead {
        revision: u64,
        result: Result<Value, CallError>,
    },
    GoalActivated {
        generation: u64,
        goal_rev: u64,
        result: Result<Value, CallError>,
    },
    GoalControlAnswer {
        attempt: u64,
        mutation: bool,
        result: Result<Value, CallError>,
    },
    DirectGoalControlAnswered {
        id: u64,
        generation: u64,
        goal_rev: u64,
        action: goat2_contracts::GoalControlAction,
        host_turn: Option<String>,
        result: Result<Value, CallError>,
    },
    /// `status_gen` when the list was asked for: a status change since then makes it stale.
    TurnsListed {
        status_gen: u64,
        result: Result<Value, CallError>,
    },
    /// config/read before a start (v1 CodexAdapterV2.ts:6597-6606); None when unread.
    ConfigRead {
        attempt: u64,
        ticket: Option<u64>,
        audio_supported: Option<bool>,
        supported: bool,
        summary: Option<String>,
        native_code_mode: Option<bool>,
    },
    AudioSupportCached {
        ticket: u64,
        model: String,
        supported: Option<bool>,
    },
    TurnStartAnswered {
        attempt: u64,
        /// Credentials ticket taken in the sending task right before turn/start was written.
        ticket: u64,
        result: Result<Value, CallError>,
    },
    CompactAnswered {
        attempt: u64,
        ticket: u64,
        result: Result<Value, CallError>,
    },
    SteerAnswered {
        steer: u64,
        result: Result<Value, CallError>,
    },
    /// turn/steer a start sent into a running turn GOAT did not start, to adopt it.
    AdoptAnswered {
        attempt: u64,
        ticket: u64,
        result: Result<Value, CallError>,
    },
    /// thread/read while a start waits behind a refused steer: whether Codex reports the thread
    /// quiet (None when unread), judged against `status_gen` when it was asked.
    StatusRead {
        status_gen: u64,
        quiet: Option<bool>,
    },
    /// thread/goal/set paused answered: the goal's status it reports, or None when the pause
    /// failed or did not answer within 10 s.
    GoalPaused { goal: Option<Value> },
    /// The session's account/rateLimits/read, sent at `generation`; None when it failed.
    UsageRead {
        generation: u64,
        read: Option<Box<crate::usage::RateLimitsRead>>,
    },
    /// The session's route read ([read_usage]); None when it failed or was unreadable.
    UsageRoute {
        route: Option<crate::probe::UsageRoute>,
    },
}

/// The answer to a settings change sent to Codex ([Actor::set_config]).
enum SettingsAnswer {
    Turn {
        turn_id: String,
        /// The settings the turn runs with if Codex applied them; None when only the reviewer
        /// changed.
        settings: Option<ActiveTurnSettings>,
        reply: oneshot::Sender<Result<(), EngineError>>,
        result: Result<Value, CallError>,
    },
    Thread {
        /// The settings the thread has if Codex accepted them; None when they are not all known.
        settings: Option<ActiveTurnSettings>,
        result: Result<Value, CallError>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActiveTurnSettings {
    model: String,
    effort: Option<String>,
    service_tier: Option<String>,
}

impl ActiveTurnSettings {
    fn from_selection(selection: &goat2_contracts::ModelSelection) -> Self {
        Self {
            model: selection.model.clone(),
            effort: runtime::reasoning_effort(selection),
            service_tier: runtime::service_tier(selection),
        }
    }

    fn summary(&self) -> String {
        format!(
            "model={}, effort={}, service_tier={}",
            self.model,
            self.effort.as_deref().unwrap_or("default"),
            self.service_tier.as_deref().unwrap_or("default"),
        )
    }
}

struct Owned {
    model: Option<String>,
    /// Turn settings (`model`, `effort`, `service_tier`) of the active Codex turn, used to detect
    /// steer mismatches since `turn/steer` carries none of those parameters.
    active_settings: Option<ActiveTurnSettings>,
    /// The turn may run with others: Codex did not answer a change, or started the turn itself
    /// with settings GOAT does not know. No steer goes in until Codex confirms some.
    settings_unknown: bool,
    /// The current Codex turn of the run. A run can span several Codex turns: one Codex started
    /// by itself to continue the thread goal joins the run (v1 goalRuns,
    /// CodexAdapterV2.ts:4044-4066).
    turn_id: String,
    /// The turn id the host knows the run by: the run's first Codex turn (or the turn it
    /// adopted). Every event of a later Codex turn of the run carries it, and a steer or stop
    /// that names it reaches the current turn.
    host_turn: String,
    /// The turn completed while the goal was active: the run waits for Codex's continuation
    /// turn until then, and otherwise ends with this outcome (v1 goalHolds,
    /// CodexAdapterV2.ts:5531-5575).
    hold: Option<(TurnOutcome, Instant)>,
    started: bool,
    interrupting: bool,
    persistent: bool,
    pause_requested: bool,
    ordinal: u32,
    /// Credentials ticket taken just before turn/start was written (auth::Rejections).
    ticket: u64,
    /// The run the host started this turn for (TurnSettings.run_id).
    run_id: Option<goat2_contracts::RunId>,
    /// The last provider retry attempt Codex announced for the run (counted on when its message
    /// names none).
    retry_attempt: Option<u32>,
    /// TurnStarted was sent (once per turn).
    announced: std::cell::Cell<bool>,
    /// Position and start time taken when an item started (v1 resolveItemPosition on
    /// item/started), kept for its item/completed: the finished item sits where it started (also
    /// where its running row was), and keeps its start time if the completion omits it.
    positions: HashMap<String, (u32, Option<i64>)>,
    /// Live output of this turn's commands, by item id (src/output.rs).
    outputs: HashMap<String, crate::output::CommandOutput>,
    /// Running MCP calls and the progress their servers report (engine/mcp_progress.rs).
    mcp_progress: mcp_progress::McpProgress,
    /// Items of this turn that completed: output for them arriving later is dropped (its
    /// stream state, cap and held-back tail are gone).
    completed: HashSet<String>,
    /// Accepted steers of this turn awaiting Codex's `item/completed` `userMessage` echo, keyed
    /// by `clientUserMessageId` (first input id of the steer batch).
    accepted_steers: HashMap<String, Vec<InputId>>,
    /// `clientId` values whose `userMessage` item completed before `turn/steer` RPC returned.
    consumed_client_ids: HashSet<String>,
    /// Non-hold `TurnCompleted` outcome deferred while one or more in-flight `turn/steer` RPCs
    /// for this turn are still awaiting an answer, so `SteerUpdated` always precedes `TurnFinished`.
    pending_finish: Option<TurnOutcome>,
    /// The Codex turn of the run that already completed a non-empty final answer. Codex can close
    /// such a turn with a second, empty `final_answer` message; it is no item (v1
    /// CodexAdapterV2.ts:4800-4830 emits a later final answer only when it has text), so it never
    /// replaces the answer the host keeps for the run.
    answered_turn: Option<String>,
    /// Agent messages of this turn that streamed non-blank text: a blank completion of one of them
    /// still goes out, so the host ends that live stream (and keeps no answer from a blank item).
    streamed_text: HashSet<String>,
    /// Whether Codex echoed a `userMessage` item for this turn (absent when a `UserPromptSubmit`
    /// hook blocked the prompt before it reached the model).
    saw_user_message: bool,
    /// Bounded, redacted reason from a Codex hook (`hook/completed`) that blocked or stopped this
    /// turn, so an empty blocked turn is never reported as a plain `Done` run (#5531).
    hook_block_reason: Option<String>,
    /// Hook run IDs for which a notice has already been emitted in this turn.
    reported_hooks: HashSet<String>,
    /// Automatic reviews of this turn's items and the notices told in it.
    reviews: actor_turns::TurnReviews,
}

enum DispatchPhase {
    GoalRead {
        command: GoalControl,
    },
    GoalMutation {
        command: GoalControl,
    },
    /// Deciding whether the thread is free (may be listing turns or waiting for a stopped turn).
    Guarding {
        listed: bool,
        quiet_wait: Option<(String, Instant)>,
        /// Codex refused this start as a steer into the running turn it names: the start waits
        /// for that turn to end instead of steering again (owner 2026-12-04; v1 failed,
        /// CodexTurnStartGuard.ts:196-205).
        refused_steer: Option<String>,
        /// When to read Codex's thread status again while waiting on `refused_steer`.
        recheck: Option<Instant>,
        /// Status reads in a row that failed or did not answer; at FOREIGN_TURN_READ_FAILURES
        /// the start is declined (nothing was sent) instead of waiting on a state Codex cannot
        /// report.
        failed_reads: u8,
    },
    /// turn/steer sent into a running turn GOAT did not start; the start adopts that turn when
    /// Codex takes the input (v1 CodexTurnStartGuard.ts:163-213).
    Adopting {
        turn: String,
    },
    /// The thread is free; reading the reasoning-summary setting. Nothing sent yet.
    Configuring,
    /// turn/start sent.
    Sending,
    /// Compaction was accepted but its turn id arrives only in turn/started.
    CompactWaiting {
        ticket: u64,
        deadline: Instant,
    },
}

/// An unopened or unreadable goal is not evidence that the thread is idle.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GoalKnowledge {
    Pending,
    Unknown,
    Verified,
}

#[derive(Clone, Copy)]
enum GoalControl {
    Show,
    Pause,
    Clear,
    Resume,
    SetClear,
    SetPaused,
}

struct Dispatch {
    attempt: u64,
    inputs: Vec<EngineInput>,
    compact: bool,
    /// A goal mutation has been scheduled: subsequent failure cannot imply no side effect.
    goal_mutated: bool,
    activate_goal: bool,
    /// Codex input items, built before anything is sent.
    input: Vec<UserInput>,
    settings: TurnSettings,
    reply: Option<oneshot::Sender<TurnStartResult>>,
    phase: DispatchPhase,
    /// P0-01.8: the host's send gate for this start's turn/start or adopting turn/steer.
    gate: Option<Arc<dyn SendGate>>,
}

struct WaitingSteer {
    turn_id: String,
    inputs: Vec<EngineInput>,
    input: Vec<UserInput>,
    reply: Option<oneshot::Sender<SteerResult>>,
    /// Waiting for the turn's native start until this instant; None once sent.
    start_deadline: Option<Instant>,
}

enum PendingKind {
    Command {
        allow_session: bool,
        available_decisions: Option<Vec<crate::protocol::server::CommandDecision>>,
    },
    FileChange,
    Permissions {
        requested: Value,
    },
    UserInput {
        ids: Vec<(String, String)>,
        /// Ids (as in the item) of the questions whose answer is a secret.
        secret: Vec<String>,
    },
    Elicitation {
        raw: Value,
    },
    ElicitationUrl,
    ElicitationForm {
        raw: Value,
    },
}

struct Pending {
    rpc_id: RpcId,
    kind: PendingKind,
    /// The allowance set current when the request opened; an answer records a session
    /// allowance only into that same set, so A -> B -> A cannot revive it (v1 binds answers to
    /// the request's approval set, CodexAdapterV2.ts:1144-1170).
    allowance_epoch: u64,
    /// The native subagent's Codex thread the request came from; its session allowance is its
    /// own (v1 `sessionAllowance(payload.threadId, ...)`, CodexAdapterV2.ts:1160-1171).
    subagent_thread: Option<String>,
}

/// How long a settings change of the running turn may take to be answered; the host waits for it.
const SETTINGS_UPDATE_LIMIT: Duration = Duration::from_secs(3);
const SETTLED_RING: usize = 64;
/// Continuation turns whose run id is kept for late events (their native subagents can report
/// long after the turn). Far above a run's practical length; v1 keeps every one (goalRuns).
const TURN_ALIASES: usize = 4096;
/// Status reads in a row that may fail while a start waits behind a refused steer.
const FOREIGN_TURN_READ_FAILURES: u8 = 3;
/// Bound the pause-before-interrupt RPC at 500 ms (ChatGPT.app `interruptConversation` parity),
/// so stopping an active turn with an active goal always pauses first without stalling interrupt.
const GOAL_PAUSE_BOUND: Duration = Duration::from_millis(500);

struct Actor {
    audio: actor_audio::AudioCache,
    /// The time zone the Codex process prints reset times in ([crate::reset_text::codex_time_zone]
    /// of its launch environment).
    codex_zone: jiff::tz::TimeZone,
    /// Marks the instance when Codex refuses its credentials on a turn.
    rejected: Arc<crate::auth::Rejections>,
    instance: String,
    /// The instance's private home never leaves in an event reason.
    redact: Redactor,
    /// What a command's live output must not show (GOAT MCP token, private home), chunk-aware.
    output_redaction: crate::output::OutputRedaction,
    options: CodexEngineOptions,
    spec_thread: ThreadId,
    cwd: String,
    additional_workspace_roots: Vec<String>,
    /// GOAT's instructions as turn/start additionalContext (crate::context), sent with every turn.
    context: Option<Map<String, Value>>,
    process_generation: u64,
    codex_thread: String,
    runtime_mode: RuntimeMode,
    child: SharedChild,
    conn: Connection,
    inbound: mpsc::UnboundedReceiver<Inbound>,
    commands: mpsc::UnboundedReceiver<Command>,
    internal: mpsc::UnboundedSender<Internal>,
    internal_rx: mpsc::UnboundedReceiver<Internal>,
    events: mpsc::UnboundedSender<EngineEvent>,
    owned: Option<Owned>,
    settled: VecDeque<String>,
    dispatch: Option<Dispatch>,
    next_attempt: u64,
    interrupt_pending: bool,
    native_running: Option<String>,
    thread_active: bool,
    /// Codex reported this thread's goal active (thread/goal/updated): it starts the next turn
    /// by itself whenever a turn completes, also right after a resume.
    goal_active: bool,
    goal_knowledge: tokio::sync::watch::Sender<GoalKnowledge>,
    goal_revision: u64,
    goal_delivery: Arc<std::sync::Mutex<GoalDelivery>>,
    held_goal: Option<Option<goat2_contracts::ProviderGoal>>,
    goal_activating: bool,
    goal_activation_stopped: bool,
    goal_activation_generation: u64,
    stopped_goal_activations: HashSet<u64>,
    /// thread/goal/set paused requests GOAT sent that have not answered yet: a turn that starts
    /// meanwhile still continues the goal.
    goal_pausing: u32,
    next_direct_goal: u64,
    direct_goals: HashMap<
        u64,
        oneshot::Sender<Result<goat2_engine_api::EngineGoalControlResult, EngineError>>,
    >,
    /// Most recent `host_turn` that emitted `EngineEvent::TurnFinished` after running, so
    /// `DirectGoalControlAnswered` can distinguish a fast-settled turn from an unstarted hold.
    last_finished_host_turn: Option<String>,
    /// Codex turns that continued a run's goal, with the run's turn id (newest last, at most
    /// TURN_ALIASES): events of such a turn, also late ones of the native subagents it spawned,
    /// reach the host under the run's id (v1 keeps every goal turn's context, goalRuns,
    /// CodexAdapterV2.ts:4061-4064).
    turn_aliases: VecDeque<(String, String)>,
    /// Bumped on every runtime-mode change, which ends the session allowances.
    allowance_epoch: u64,
    /// thread/start or thread/resume answered with a busy thread. The first start then always
    /// lists turns before sending (v1 CodexTurnStartGuard.ts:58-73), whatever status
    /// notifications were queued around that answer.
    resume_busy: bool,
    /// Bumped on every thread status and turn start/completion notification.
    status_gen: u64,
    stopped_turns: HashSet<String>,
    /// The account's rate limits as merged so far (src/usage.rs).
    usage: crate::usage::AccountUsage,
    /// Whether [Self::usage] is reported to the host at all ([read_usage]).
    usage_route: UsageRouteState,
    /// Codex native subagents of this thread (src/subagents.rs).
    subagents: crate::subagents::Subagents,
    early: Vec<Inbound>,
    pending: HashMap<String, Pending>,
    allowance: SessionAllowance,
    /// Session allowances of native subagents' threads, each its own (v1 sessionApprovals by
    /// native thread id).
    subagent_allowances: HashMap<String, SessionAllowance>,
    /// The files of running file changes, by [file_change_key]: item ids repeat across threads.
    file_change_kinds: HashMap<String, Vec<(String, Value)>>,
    steers: HashMap<u64, WaitingSteer>,
    next_steer: u64,
    stop_deadline: Option<Instant>,
    /// P0-03.2 (v1 #3444): turns Codex started after GOAT had settled their start (a late
    /// turn/start answer), each with the end of its stop grace. GOAT interrupted them; one still
    /// running at its deadline ends the process, as an owned turn's stop does ([Self::stop_deadline]).
    /// One not seen running then (queued behind another turn) is checked again a grace later.
    /// Only these turns, never a foreign turn GOAT did not start (its stop kills nothing).
    late_stops: HashMap<String, Instant>,
    /// Late answers that came while a newer start was out: that start may adopt the turn; if it
    /// settles without owning it, the turn is stopped like any late turn.
    late_deferred: HashSet<String>,
    idle_deadline: Option<Instant>,
    /// Part 4 P4-D: shared with [CodexSession::has_pending_background_work].
    busy: Arc<std::sync::atomic::AtomicBool>,
    /// SB-04: Codex background terminals of this process keep it busy ([terminal_watch]).
    terminals: terminal_watch::TerminalWatch,
    /// Last native Code Mode flag emitted via [EngineEvent::NativeCodeModeDetected] for this
    /// session, so repeated `config/read` calls do not spam duplicate capability events.
    native_code_mode_reported: Option<bool>,
    /// Last active start-hold emitted via [EngineEvent::StartHoldChanged], deduplicated.
    start_hold: Option<goat2_contracts::RunStartHold>,
    /// Strict MCP-only sandbox allowlist (when started via `start_strict_mcp_session`).
    strict_mcp_only_tools: Option<Vec<String>>,
    /// Bot API confinement: provider requests are declined in the driver, and turns stay
    /// approval-required.
    bot_api_confined: bool,
    /// Codex hooks waiting for the person's trust review (engine/hook_trust.rs).
    hook_trust: hook_trust::HookTrust,
    /// Latest turn settings applied via `set_config` or `start_turn`.
    configured_settings: Option<ActiveTurnSettings>,
    /// Turn settings of the last owned turn that ran in this session, guarding adopting steers
    /// against silently dropping a model/effort/service_tier change.
    last_turn_settings: Option<ActiveTurnSettings>,
    /// What the thread's settings are known to be: a turn Codex starts by itself runs with them.
    thread_settings: Option<ActiveTurnSettings>,
    settings_answers: mpsc::UnboundedSender<SettingsAnswer>,
    settings_answers_rx: mpsc::UnboundedReceiver<SettingsAnswer>,
    /// turn/settings/update calls not answered yet: the turn's settings are not certain meanwhile.
    turn_settings_in_flight: u32,
    /// Codex does not know the method: it is not asked again in this session.
    turn_settings_unsupported: bool,
    thread_settings_unsupported: bool,
    /// Notices that wait for a turn to show them in.
    session_notices: actor_turns::SessionNotices,
    /// Secret answers the person gave, shared with the session's own reads.
    answered_secrets: AnsweredSecrets,
    /// Shared with [CodexSession::is_exited].
    ended: Arc<std::sync::atomic::AtomicBool>,
    /// A reason here ends the process at once ([CodexSession::force_shutdown]).
    force_stop: tokio::sync::watch::Receiver<Option<String>>,
    exited: bool,
}

/// The Codex process, taken by whoever ends it: the driver, or a forced stop while the driver is
/// busy. Its owner keeps the lock until the process is gone, so nobody signals a reused id.
type SharedChild = Arc<tokio::sync::Mutex<Option<ChildProcess>>>;

fn file_change_key(thread_id: &str, item_id: &str) -> String {
    format!("{thread_id}\0{item_id}")
}

fn far_future() -> Instant {
    Instant::now() + Duration::from_secs(86_400 * 365)
}

mod actor_audio;
mod actor_control;
mod actor_dispatch;
mod actor_internal;
mod actor_loop;
mod actor_notifications;
mod actor_timers;
mod actor_turns;
mod hook_trust;
mod mcp_progress;
mod terminal_watch;

/// The Codex thread a notification names when it carries turns or items of one.
fn notification_thread(notification: &Notification) -> Option<&str> {
    match notification {
        Notification::ThreadStatusChanged { thread_id, .. }
        | Notification::ThreadArchived { thread_id }
        | Notification::ThreadUnarchived { thread_id }
        | Notification::ThreadClosed { thread_id } => Some(thread_id),
        Notification::TurnStarted(n) | Notification::TurnCompleted(n) => Some(&n.thread_id),
        Notification::ItemStarted(n) | Notification::ItemCompleted(n) => Some(&n.thread_id),
        Notification::HookStarted(n) | Notification::HookCompleted(n) => Some(&n.thread_id),
        Notification::AutoReviewStarted(n) | Notification::AutoReviewCompleted(n) => {
            Some(&n.thread_id)
        }
        Notification::StrictReviewRequired(n) => Some(&n.thread_id),
        Notification::GuardianWarning(n) => Some(&n.thread_id),
        Notification::ModelRerouted(n) => Some(&n.thread_id),
        Notification::SafetyBuffering(n) => Some(&n.thread_id),
        Notification::McpStartupStatus(n) => n.thread_id.as_deref(),
        _ => None,
    }
}

fn waiting_ctx<'a>(
    thread_id: &'a ThreadId,
    turn_id: &'a str,
    native_item_id: &'a str,
    request_id: &'a RequestId,
    ordinal: u32,
    now_ms: i64,
) -> WaitingCtx<'a> {
    WaitingCtx {
        thread_id,
        turn_id,
        native_item_id,
        request_id,
        ordinal,
        now_ms,
    }
}

/// Inputs batched into one turn are separate messages; v1 sends each as its own text input.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[allow(dead_code)]
fn _assert_user_input(_: UserInput) {}

#[cfg(test)]
mod tail_tests {
    use super::diagnostics::line_tail;

    /// API-key final review: a diagnostic cut starts at a line, so no cut key part is kept.
    #[test]
    fn a_cut_diagnostic_starts_at_a_whole_line() {
        assert_eq!(line_tail("short", 100), "short");
        let text = "key sk-proj-0123456789abcdef\nline two\nline three";
        // A cut inside a line drops that line whole; a cut on a line start keeps it.
        assert_eq!(line_tail(text, 15), "line three");
        assert_eq!(line_tail(text, 20), "line two\nline three");
        assert_eq!(line_tail("one very long line without breaks", 5), "");
    }
}

#[cfg(test)]
mod bot_api_confinement_tests;
#[cfg(test)]
mod compaction_tests;
#[cfg(test)]
mod external_mcp_tests;
#[cfg(test)]
mod resume_fallback_tests;
#[cfg(test)]
mod test_actor;
#[cfg(test)]
mod turn_order_tests;

#[cfg(test)]
mod goal_mapping_tests {
    use super::*;

    #[test]
    fn oversized_goal_is_bounded_and_fits_a_log_line() {
        for input in ["x".repeat(20_000), "\"\\\u{0000}雪".repeat(5_000)] {
            let value =
                json!({"objective": input, "status":"active", "tokensUsed":1, "timeUsedSeconds":2});
            let goal = redact_goal(&Redactor::default(), provider_goal(&value).unwrap()).unwrap();
            assert!(goal.objective.chars().count() <= 4_000);
            assert!(goal.objective.ends_with('…'));
            assert_eq!(goal.token_budget, Some(None));
            let line = goat2_contracts::LogLine::new(
                2,
                "2026-12-04T00:00:00Z",
                goat2_contracts::LogEvent::GoalUpdated(goat2_contracts::GoalUpdated {
                    goal: Some(goal),
                }),
            );
            assert!(serde_json::to_vec(&line).unwrap().len() < 64 * 1024);
        }
        let goal = provider_goal(&json!({"objective":"x".repeat(4_000), "status":"active", "tokensUsed":1, "timeUsedSeconds":2})).unwrap();
        let redactor = Redactor::default().with_extra_secrets(["x".to_string()]);
        let redacted = redact_goal(&redactor, goal).unwrap();
        assert_eq!(redacted.objective.chars().count(), 4_000);
        assert!(redacted.objective.ends_with('…'));
        // Redact before truncating, including a secret straddling the cutoff.
        let crossing = format!("{}secret", "x".repeat(3_996));
        let goal = provider_goal(
            &json!({"objective":crossing,"status":"active","tokensUsed":1,"timeUsedSeconds":2}),
        )
        .unwrap();
        let redactor = Redactor::default().with_extra_secrets(["secret".to_string()]);
        let redacted = redact_goal(&redactor, goal).unwrap();
        assert!(!redacted.objective.contains("sec"));
    }

    #[test]
    fn failed_goal_delivery_allows_identical_retry() {
        let goal = provider_goal(
            &json!({"objective":"Ship", "status":"active", "tokensUsed":1, "timeUsedSeconds":2}),
        )
        .unwrap();
        let mut delivery = GoalDelivery::default();
        assert!(delivery.should_publish(&goal));
        assert!(!delivery.should_publish(&goal));
        delivery.recorded(&goal, false);
        assert!(delivery.should_publish(&goal));
        delivery.recorded(&goal, true);
        assert!(!delivery.should_publish(&goal));
    }
}
