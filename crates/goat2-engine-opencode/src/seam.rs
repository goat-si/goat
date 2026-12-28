//! The seams between the shared core and the two OpenCode generations.
//!
//! The core (selection, owned/external server lifetime, [crate::runtime::http], [crate::runtime::sse],
//! the [Sink] that turns events into [goat2_engine_api::EngineEvent]s, and the
//! [goat2_engine_api::EngineFactory] / [goat2_engine_api::EngineSession] glue) calls each
//! generation through three entry points with the same shape in [crate::v1] and [crate::v2]:
//!
//! - `start(StartParams, Arc<dyn Sink>) -> Result<Box<dyn Backend>, EngineError>`
//! - `probe(ProbeParams) -> ProbeReport` (OpenCode 2 also takes the dispatch's selection and its
//!   start time, as index.ts passed `select` and `startedAt` to `probeOpenCode2`)
//! - `generate_text(TextParams) -> Result<serde_json::Value, EngineError>`
//!
//! The vocabulary is the one `apps/engine-helper` engines used towards their host
//! (`apps/engine-helper/src/engine.ts` EngineHost/EngineSession, events in
//! `apps/engine-helper/PROTOCOL.md`), so each TypeScript engine ports one-to-one: where the TS code
//! called `host.emit({type: "item_completed", ...})` the Rust code calls [Sink::item_completed].
//! Items stay JSON shaped like the TS `item(...)` helper builds them (a goat2-contracts TurnItem
//! without threadId, runId, ordinal and providerThreadId); the sink fills those fields and validates
//! the result, dropping an item that does not validate with a log line, exactly as
//! `crates/goat2-engine-sdk/src/helper/translator.rs` did for helper lines.

use std::path::PathBuf;

use async_trait::async_trait;
use goat2_contracts::{
    ChatAttachment, ContentStreamKind, GoalControlAction, InputId, ModelSelection,
    ProviderCapabilities, ProviderGoal, ProviderInteractionMode, ProviderProbeResult,
    ProviderUsageSnapshot, RequestKind, RuntimeMode, ThreadId, ThreadTokenUsageSnapshot,
    TurnItemStatus,
};
use goat2_engine_api::{
    EngineError, EngineGoalControlResult, Instructions, McpEndpoint, ProgramStatus, RequestAnswer,
    ResolvedExternalMcpServer, RunningProgram, SessionSkills, SteerResult, SteerStatus,
    SubagentDetail, TurnOutcome, TurnStartResult,
};
use goat2_engine_sdk::catalog::ProbeCatalogUpdate;
use serde_json::Value;

/// A configured external OpenCode server (provider instance `serverUrl` / `serverPassword`).
/// GOAT never starts or stops it. `Debug` never prints the password.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ExternalServer {
    /// Trimmed, non-empty; not yet validated as http(s).
    pub url: String,
    /// Empty when none; never falls back to an inherited `OPENCODE_SERVER_PASSWORD`.
    pub password: String,
}

impl std::fmt::Debug for ExternalServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalServer")
            .field("url", &crate::runtime::http::safe_origin(&self.url))
            .field(
                "password",
                &(!self.password.is_empty()).then_some("<redacted>"),
            )
            .finish()
    }
}

/// One input with the saved file of each attachment resolved by the host's attachment resolver
/// (`None` when it could not be found), as the helper's `turn.start` inputs carried them.
/// `Debug` prints the id, kind and sizes only: never the text or a file path.
#[derive(Clone)]
pub(crate) struct Input {
    pub input_id: InputId,
    pub text: String,
    pub attachments: Vec<(ChatAttachment, Option<PathBuf>)>,
}

impl std::fmt::Debug for Input {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Input")
            .field("input_id", &self.input_id)
            .field("text_bytes", &self.text.len())
            .field("attachments", &self.attachments.len())
            .finish_non_exhaustive()
    }
}

/// The settings one turn (or an in-session switch) runs with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Settings {
    pub model_selection: ModelSelection,
    pub runtime_mode: RuntimeMode,
    pub interaction_mode: ProviderInteractionMode,
}

/// Everything a backend needs to start or resume one thread's session (the helper's
/// `initialize` params, typed). `Debug` is hand-written so secrets never print.
#[derive(Clone)]
pub(crate) struct StartParams {
    pub thread_id: ThreadId,
    pub cwd: PathBuf,
    /// The engine's own session id to resume (only an OpenCode engine ref).
    pub resume: Option<String>,
    pub settings: Settings,
    /// GOAT's MCP endpoint: URL and bearer token (a secret).
    pub mcp: McpEndpoint,
    pub instructions: Option<Instructions>,
    /// Binary, args and env (skills runtime env already merged as the helper got it).
    pub launch: Option<crate::select::Cli>,
    pub external_mcp_servers: Vec<ResolvedExternalMcpServer>,
    pub native_subagent_limit: Option<u32>,
    pub skills: SessionSkills,
    pub instance_id: String,
    pub external: Option<ExternalServer>,
    /// Folders beside `cwd` that the person gave the thread.
    pub additional_workspace_roots: Vec<PathBuf>,
}

impl std::fmt::Debug for StartParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StartParams")
            .field("thread_id", &self.thread_id)
            .field("resume", &self.resume.is_some())
            .field("settings", &self.settings)
            .field("launch", &self.launch)
            .field("external_mcp_servers", &self.external_mcp_servers.len())
            .field("native_subagent_limit", &self.native_subagent_limit)
            .field("instance_id", &self.instance_id)
            .field("external", &self.external)
            .field(
                "additional_workspace_roots",
                &self.additional_workspace_roots.len(),
            )
            .finish_non_exhaustive()
    }
}

/// One probe (the helper's `probe` params, typed).
#[derive(Debug, Clone)]
pub(crate) struct ProbeParams {
    pub instance_id: String,
    /// None = the machine lists; Some = that folder's skills and commands.
    pub cwd: Option<PathBuf>,
    pub launch: Option<crate::select::Cli>,
    pub external: Option<ExternalServer>,
}

/// One structured text generation (the helper's `generate_text` params, typed).
#[derive(Clone)]
pub(crate) struct TextParams {
    pub model: String,
    pub reasoning_effort: Option<String>,
    pub prompt: String,
    pub timeout: std::time::Duration,
    pub launch: Option<crate::select::Cli>,
    pub instance_id: String,
    pub external: Option<ExternalServer>,
}

impl std::fmt::Debug for TextParams {
    /// The prompt and folder are never printed.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextParams")
            .field("model", &self.model)
            .field("reasoning_effort", &self.reasoning_effort)
            .field("timeout", &self.timeout)
            .field("instance_id", &self.instance_id)
            .field("external", &self.external)
            .finish_non_exhaustive()
    }
}

/// What a generation's probe found: the probe result plus the side fields the helper's probe
/// answer carried next to it (`capabilities`, `usage` / `usageClear`, skills and commands).
#[derive(Debug, Clone)]
pub(crate) struct ProbeReport {
    pub probe: ProviderProbeResult,
    /// The selected generation's flags (OpenCode 2); None = the static v1 set.
    pub capabilities: Option<ProviderCapabilities>,
    pub usage: UsageReport,
    pub catalog: ProbeCatalogUpdate,
}

/// Usage limits a probe read.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum UsageReport {
    Unchanged,
    Snapshot(ProviderUsageSnapshot),
    Clear,
}

/// Log levels of the helper's `log` lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogLevel {
    Debug,
    Warn,
}

/// What a backend may do towards the host (the TS `EngineHost.emit` vocabulary, one method per
/// event type of `apps/engine-helper/PROTOCOL.md` "Helper -> host: events"). Items are JSON
/// TurnItems without threadId, runId, ordinal and providerThreadId. Every method is synchronous
/// and never blocks: the sink queues.
pub(crate) trait Sink: Send + Sync {
    fn text_delta(&self, turn_id: &str, item_id: &str, text: &str);
    fn content_delta(&self, turn_id: &str, item_id: &str, kind: ContentStreamKind, text: &str);
    /// A tool still runs (status `running`, no `completedAt`, no output). Shown live until
    /// [Sink::item_completed] with the same id and never stored, so a sink without live rows
    /// ignores it. A backend may call it again with a newer snapshot of the same item.
    fn item_started(&self, _turn_id: &str, _item: Value) {}
    /// `locator`: `Some((turn_id, item_id))` when the item can be read back later.
    fn item_completed(&self, turn_id: &str, item: Value, locator: Option<(String, String)>);
    fn request_opened(
        &self,
        turn_id: &str,
        key: &str,
        item_id: Option<&str>,
        kind: RequestKind,
        summary: &str,
        item: Option<Value>,
    );
    fn request_closed(&self, key: &str);
    fn session_request_opened(
        &self,
        key: &str,
        item_id: Option<&str>,
        kind: RequestKind,
        summary: &str,
        item: Option<Value>,
    );
    fn continuation_requested(&self, key: &str, text: &str);
    fn continuation_withdrawn(&self, key: &str);
    fn auth_required(
        &self,
        turn_id: Option<&str>,
        url: Option<&str>,
        message: &str,
        key: Option<&str>,
    );
    /// Notify the host of a usage-limit event (including retries carrying an explicit reset time).
    fn usage_limited(&self, _turn_id: Option<&str>, _message: &str, _reset_at: Option<&str>) {}
    /// OpenCode tries again after a failure no retry can fix; the host ends the turn.
    fn provider_retry(
        &self,
        _turn_id: &str,
        _failure: goat2_contracts::ProviderFailure,
        _retry: goat2_contracts::ProviderRetry,
    ) {
    }
    /// Tell the host what a provider error said about the account.
    fn account_signal(&self, signal: goat2_engine_api::AccountSignal);
    fn token_usage(&self, turn_id: Option<&str>, usage: ThreadTokenUsageSnapshot);
    fn subagent_update(
        &self,
        turn_id: Option<&str>,
        subagent_id: &str,
        status: TurnItemStatus,
        title: Option<&str>,
        progress: Option<&str>,
    );
    /// The session's native goal changed; None: it has none.
    fn goal_updated(&self, goal: Option<ProviderGoal>);
    fn turn_finished(&self, turn_id: &str, outcome: TurnOutcome);
    fn steer_updated(&self, turn_id: &str, input_ids: Vec<InputId>, status: SteerStatus);
    /// The engine is gone for good (server died, stream lost beyond repair): the session ends.
    /// The sink reports the first call; later calls are ignored.
    fn exited(&self, reason: &str);
    /// Diagnostics for the host log; the sink scrubs secrets before logging.
    fn log(&self, level: LogLevel, message: &str);
    /// Register credentials the backend made at run time (an owned server's password and its
    /// Basic token, [crate::runtime::server::Server::redaction_secrets]) so every later event
    /// and log line is scrubbed of them. Call it right after the server opens.
    fn add_secrets(&self, secrets: &[String]) {
        let _ = secrets;
    }
    /// ISO-8601 now (injectable in tests).
    fn now(&self) -> String;
}

/// One live session of one generation (the TS `EngineSession` of
/// `apps/engine-helper/src/engine.ts`). The core wraps it in the
/// [goat2_engine_api::EngineSession] the host sees.
#[async_trait]
pub(crate) trait Backend: Send + Sync {
    /// The engine's own session id (written to the card as the engine ref).
    fn engine_ref(&self) -> String;
    /// OpenCode 2: accepted steers still in the durable inbox are taken back on the next start,
    /// so the core reports unsettled steers as cancelled when the session dies.
    fn unread_steers_cancelled_on_exit(&self) -> bool {
        false
    }
    /// The generation's own capability flags, when they differ from the factory's.
    fn live_capabilities(&self) -> Option<ProviderCapabilities> {
        None
    }
    /// The owned server's process group ([crate::runtime::server::Server::process_group_id]),
    /// for the host's memory accounting; None for an external server.
    fn process_group_id(&self) -> Option<i32> {
        None
    }
    /// Work that lives in this session's server and would die with it, which the host cannot see
    /// ([goat2_engine_api::EngineSession::has_pending_background_work]).
    fn has_pending_background_work(&self) -> bool;
    /// The program of the owned server; None for an external one. The path is raw: the core
    /// scrubs it.
    fn running_program(&self) -> Option<RunningProgram>;
    /// Whether that program is still the one on disk.
    fn program_status(&self) -> ProgramStatus;
    /// The transcript of the child session behind subagent item `item_id`, only when this session
    /// owns that child. It is raw: the core scrubs it and cuts it to the contract's limits.
    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<SubagentDetail>, EngineError>;
    /// Stop the subagent behind item `item_id` and what it started, and nothing else. Its end arrives as
    /// an event. [EngineError::Unavailable] when it does not run.
    async fn stop_subagent(&self, item_id: &str) -> Result<(), EngineError>;
    /// Pause, resume or clear the session's native goal.
    async fn goal_control(
        &self,
        action: GoalControlAction,
    ) -> Result<EngineGoalControlResult, EngineError> {
        let _ = action;
        Err(EngineError::Unsupported(
            "this OpenCode version has no goals".into(),
        ))
    }
    async fn start_turn(&self, inputs: Vec<Input>, settings: Settings) -> TurnStartResult;
    async fn steer(&self, turn_id: &str, inputs: Vec<Input>) -> SteerResult;
    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError>;
    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError>;
    /// Engines without an in-session switch answer [EngineError::Unsupported].
    async fn set_config(&self, settings: Settings) -> Result<(), EngineError>;
    /// Engines without continuations, or that no longer hold `key`, answer Declined.
    async fn start_continuation(
        &self,
        key: &str,
        inputs: Vec<Input>,
        settings: Settings,
    ) -> TurnStartResult;
    async fn withdraw_memory(&self, instructions: Option<Instructions>) -> Result<(), EngineError>;
    async fn shutdown(&self);
    /// [Backend::shutdown] without its graceful steps: an owned server's process group is killed at
    /// once. Idempotent, also while a shutdown is under way.
    async fn force_shutdown(&self);
}

/// The first `limit` UTF-16 units of `text` (JavaScript's `slice(0, limit)`, never half a character).
pub(crate) fn utf16_prefix(text: &str, limit: usize) -> &str {
    let mut units = 0;
    for (index, ch) in text.char_indices() {
        units += ch.len_utf16();
        if units > limit {
            return &text[..index];
        }
    }
    text
}
