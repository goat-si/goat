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

use std::collections::{BTreeMap, HashMap, VecDeque};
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

/// Maximum single stdout JSONL line accepted from the Claude CLI (matching `goat2-engine-sdk`'s
/// `MAX_RECORD_BYTES`: tool output read bound plus 16 MiB envelope). Oversized lines are discarded
/// without OOM so the live session stays up.
pub(crate) const MAX_RECORD_BYTES: usize =
    goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES + 16 * 1024 * 1024;
const READER_BUF_CAPACITY: usize = 64 * 1024;

/// LF-delimited bounded stdout reader using `fill_buf()` + lossy UTF-8 decoding.
/// Oversized lines are discarded without buffering past `max_line_bytes`, and invalid UTF-8 bytes
/// are replaced with U+FFFD so a single bad byte never tears down the live session.
async fn read_bounded_lines<R, F, D>(
    stdout: R,
    max_line_bytes: usize,
    mut on_line: F,
    mut on_oversized: D,
) -> std::io::Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
    F: FnMut(&str),
    D: FnMut(usize),
{
    let mut reader = BufReader::with_capacity(READER_BUF_CAPACITY, stdout);
    let mut line: Vec<u8> = Vec::new();
    let mut dropping = false;
    let mut dropped_bytes: usize = 0;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if dropping {
                on_oversized(dropped_bytes);
            } else if !line.is_empty() {
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                let text = String::from_utf8_lossy(&line);
                on_line(&text);
            }
            return Ok(());
        }
        let (chunk, newline) = match available.iter().position(|byte| *byte == b'\n') {
            Some(at) => (&available[..at], true),
            None => (available, false),
        };
        if dropping {
            dropped_bytes = dropped_bytes.saturating_add(chunk.len());
        } else if line.len().saturating_add(chunk.len()) > max_line_bytes {
            dropped_bytes = line.len().saturating_add(chunk.len());
            line.clear();
            line.shrink_to(0);
            dropping = true;
        } else {
            line.extend_from_slice(chunk);
        }
        let consumed = chunk.len() + usize::from(newline);
        reader.consume(consumed);
        if !newline {
            continue;
        }
        if dropping {
            on_oversized(dropped_bytes);
            dropping = false;
            dropped_bytes = 0;
        } else {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let text = String::from_utf8_lossy(&line);
            on_line(&text);
            line.clear();
            if line.capacity() > READER_BUF_CAPACITY {
                line.shrink_to(READER_BUF_CAPACITY);
            }
        }
    }
}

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

/// Finds the saved file of an attachment (the host knows the thread folder).
pub type AttachmentResolver =
    Arc<dyn Fn(&ThreadId, &ChatAttachment) -> Option<PathBuf> + Send + Sync>;

/// Finds a thread's attachments folder (the host knows the thread folder).
pub type AttachmentsDir = Arc<dyn Fn(&ThreadId) -> Option<PathBuf> + Send + Sync>;

/// Driver options. Defaults carry v1's values.
#[derive(Clone)]
pub struct ClaudeEngineOptions {
    pub launch: LaunchOptions,
    /// v1 `CLAUDE_BOOT_TIMEOUT` (5 minutes).
    pub boot_timeout: Duration,
    /// v1 `CLAUDE_MCP_REGISTRATION_TIMEOUT` (90 seconds).
    pub mcp_registration_timeout: Duration,
    /// Deadline for `set_model`, `set_permission_mode` and `interrupt` answers (the Python SDK's
    /// 60 second default; the TS SDK has none).
    pub control_timeout: Duration,
    /// v1 `CLAUDE_STOP_CONFIRM_TIMEOUT_MS` (10 seconds): the deadline for the `interrupt` answer
    /// and, after the CLI is closed, for the stop to be confirmed.
    pub interrupt_settle_timeout: Duration,
    /// How long a steer waits for Claude's `command_lifecycle` acknowledgement.
    pub steer_ack_timeout: Duration,
    /// v1 `CLAUDE_GOAT_MCP_TOOL_TIMEOUT_MS` (65 minutes): GOAT's wait tools block up to an hour.
    pub mcp_tool_timeout_ms: u64,
    pub attachments: Option<AttachmentResolver>,
    /// The thread's attachments folder, readable by Claude through `--add-dir` (v1 passes
    /// `attachmentsDir` after the cwd, ClaudeAdapterV2.ts:737-743).
    pub attachments_dir: Option<AttachmentsDir>,
    /// Test seam: called with the process generation and the raw line after a stdout line is
    /// received and before it is applied, so tests can hold a frame across a generation change.
    #[doc(hidden)]
    pub frame_hook: Option<FrameHook>,
    /// Test seam: called with each line after it is written to stdin and before the write is
    /// acknowledged, so tests can hold an acknowledgement while Claude's answer is read.
    #[doc(hidden)]
    pub write_hook: Option<WriteHook>,
}

/// See [ClaudeEngineOptions::write_hook].
pub type WriteHook = Arc<dyn Fn(&str) + Send + Sync>;

/// See [ClaudeEngineOptions::frame_hook].
pub type FrameHook = Arc<dyn Fn(u64, &str) + Send + Sync>;

impl Default for ClaudeEngineOptions {
    fn default() -> Self {
        Self {
            launch: LaunchOptions::default(),
            boot_timeout: Duration::from_secs(5 * 60),
            mcp_registration_timeout: Duration::from_secs(90),
            control_timeout: Duration::from_secs(60),
            interrupt_settle_timeout: Duration::from_secs(10),
            steer_ack_timeout: Duration::from_secs(10),
            mcp_tool_timeout_ms: 65 * 60 * 1000,
            attachments: None,
            attachments_dir: None,
            frame_hook: None,
            write_hook: None,
        }
    }
}

impl std::fmt::Debug for ClaudeEngineOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClaudeEngineOptions")
            .field("launch", &self.launch)
            .finish_non_exhaustive()
    }
}

/// Per-instance cached usage metadata populated by `get_usage` probes and live `rate_limit_event`
/// frames so concurrent sessions and probes merge cleanly without losing probed windows or
/// overwriting fresher live updates.
#[derive(Debug, Clone, Default)]
struct CachedClaudeUsage {
    names: usage::ClaudeScopedLimitNames,
    windows: Vec<ProviderUsageWindow>,
    last_live_ms: Option<i64>,
}

type ClaudeUsageCache = Arc<Mutex<HashMap<String, CachedClaudeUsage>>>;
type ClaudeModelRoutes = Arc<Mutex<HashMap<String, BTreeMap<String, String>>>>;

fn resolve_instance_model_id(
    model_routes: &ClaudeModelRoutes,
    instance_id: &str,
    model_id: &str,
) -> String {
    model_routes
        .lock()
        .ok()
        .and_then(|map| {
            map.get(instance_id)
                .map(|routes| crate::models::resolve_routed_model(model_id, routes))
        })
        .unwrap_or_else(|| model_id.to_owned())
}

fn apply_instance_model_route(
    model_routes: &ClaudeModelRoutes,
    instance_id: &str,
    model: &mut CompiledModel,
) {
    model.api_model_id = resolve_instance_model_id(model_routes, instance_id, &model.api_model_id);
}

/// Starts one `claude` process per thread.
#[derive(Debug, Clone, Default)]
pub struct ClaudeEngineFactory {
    pub options: ClaudeEngineOptions,
    /// Running sign-ins, one per provider instance.
    auth: Arc<crate::auth::AuthFlows>,
    /// Probed scoped limit names and latest windows per provider instance.
    usage_cache: ClaudeUsageCache,
    /// Probed canonical-slug -> wire-model routes (Bedrock / Vertex) per provider instance.
    model_routes: ClaudeModelRoutes,
}

impl ClaudeEngineFactory {
    pub fn new(options: ClaudeEngineOptions) -> Self {
        Self {
            options,
            auth: Arc::default(),
            usage_cache: Arc::default(),
            model_routes: Arc::default(),
        }
    }

    /// Start a Claude session and return the concrete [ClaudeSession] handle alongside its event
    /// stream and [EngineRef], enabling callers inside `goat2-engine-claude` (or typed host hooks)
    /// to invoke Claude-specific non-chat controls (`stop_task`, `rewind_files`,
    /// `get_context_usage`, `set_proactivity_level`) and background-work idle protection checks.
    pub async fn start_claude_session(
        &self,
        spec: SessionSpec,
    ) -> Result<
        (
            ClaudeSession,
            mpsc::UnboundedReceiver<EngineEvent>,
            EngineRef,
        ),
        EngineError,
    > {
        start_session_parts(
            self.options.clone(),
            spec,
            Arc::clone(&self.usage_cache),
            Arc::clone(&self.model_routes),
            None,
        )
        .await
    }
}

#[async_trait]
impl EngineFactory for ClaudeEngineFactory {
    fn supports_plan_mode(&self, _: &goat2_contracts::ProviderProbeResult) -> bool {
        true
    }
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        start_session(
            self.options.clone(),
            spec,
            Arc::clone(&self.usage_cache),
            Arc::clone(&self.model_routes),
            None,
        )
        .await
    }

    /// P0-01.8: the gate covers every write of the session's instructions (the `initialize` of
    /// the first start and of each reopen; see [Inner::spawn]).
    fn send_gate_support(&self) -> bool {
        true
    }

    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        start_session(
            self.options.clone(),
            spec,
            Arc::clone(&self.usage_cache),
            Arc::clone(&self.model_routes),
            gate,
        )
        .await
    }

    fn terminal_resume(
        &self,
        target: &ProviderTarget,
        session: &EngineRef,
        engine: &goat2_contracts::EngineConfig,
    ) -> Result<TerminalLaunch, EngineError> {
        if session.driver != EngineDriver::ClaudeAgent {
            return Err(EngineError::Unsupported("terminal_resume".into()));
        }
        let (launch, _) = instance_launch(&self.options.launch, Some(target));
        let mut compiled = CompiledModel::compile(&engine.model_selection);
        apply_instance_model_route(
            &self.model_routes,
            target.instance_id.as_str(),
            &mut compiled,
        );
        let args = crate::launch::terminal_resume_args(
            &launch,
            &engine.cwd,
            &compiled,
            PermissionMode::for_runtime_mode(engine.runtime_mode.clone()),
            &session.id,
        )
        .map_err(EngineError::StartFailed)?;
        let (removed, overrides) = crate::probe::cli_env(&launch);
        let env = std::env::vars_os()
            .chain(
                overrides
                    .into_iter()
                    .map(|(key, value)| (key.into(), value.into())),
            )
            .filter(|(key, _)| {
                !removed.contains(key)
                    && !crate::launch::REMOVED_ENV_PREFIXES
                        .iter()
                        .any(|prefix| key.as_encoded_bytes().starts_with(prefix.as_bytes()))
            })
            .collect();
        Ok(TerminalLaunch {
            program: launch.binary,
            args,
            env,
            display_args: vec!["--resume".into(), session.id.clone()],
        })
    }

    fn capabilities(&self) -> ProviderCapabilities {
        crate::capabilities::claude_capabilities()
    }

    /// Claude `can_use_tool` approvals carry verified tool identity, redact screen tool payloads,
    /// and suppress `always_allow` caching for screen calls.
    fn screen_approval_identity(&self) -> bool {
        true
    }

    async fn probe(&self) -> Result<ProviderProbeResult, EngineError> {
        Ok(crate::probe::probe(&self.options.launch).await)
    }

    /// The instance's own binary, environment and Claude home: a second account's sign-in
    /// state is read from its home, not the shared one.
    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        let (launch, _) = instance_launch(&self.options.launch, Some(target));
        Ok(crate::probe::probe(&launch).await)
    }

    async fn probe_workspace(
        &self,
        target: &ProviderTarget,
        cwd: &str,
    ) -> Result<goat2_engine_api::WorkspaceProbeResult, EngineError> {
        let (launch, _) = instance_launch(&self.options.launch, Some(target));
        Ok(crate::probe::probe_workspace(&launch, cwd).await)
    }

    async fn probe_instance_full(
        &self,
        target: &ProviderTarget,
        _options: &ProbeOptions,
    ) -> Result<ProbeOutcome, EngineError> {
        let (launch, _) = instance_launch(&self.options.launch, Some(target));
        let probe_started_ms = util::now_ms();
        let crate::probe::ClaudeFullProbe {
            probe,
            mut usage,
            scoped_limit_names: names,
            model_routes: routes,
        } = crate::probe::probe_with_usage(&launch, &target.instance_id).await;
        if let Some(routes) = routes
            && let Ok(mut route_map) = self.model_routes.lock()
        {
            if routes.is_empty() {
                route_map.remove(target.instance_id.as_str());
            } else {
                route_map.insert(target.instance_id.to_string(), routes);
            }
        }
        if let Ok(mut cache) = self.usage_cache.lock() {
            match &mut usage {
                ProbeUsageUpdate::Clear => {
                    cache.remove(target.instance_id.as_str());
                }
                ProbeUsageUpdate::Snapshot(snapshot) if snapshot.status.is_none() => {
                    let entry = cache.entry(target.instance_id.to_string()).or_default();
                    entry.names = names.unwrap_or_default();
                    if entry
                        .last_live_ms
                        .is_some_and(|live_ms| live_ms > probe_started_ms)
                    {
                        // Live events arrived while the probe was in flight: add any probed-only
                        // windows and backfill missing resets_at without clobbering live values.
                        for probed_window in &snapshot.windows {
                            if let Some(existing) =
                                entry.windows.iter_mut().find(|w| w.id == probed_window.id)
                            {
                                if existing.resets_at.is_none() {
                                    existing.resets_at = probed_window.resets_at.clone();
                                }
                                if existing.window_duration_mins.is_none() {
                                    existing.window_duration_mins =
                                        probed_window.window_duration_mins;
                                }
                            } else {
                                entry.windows.push(probed_window.clone());
                            }
                        }
                        usage::sort_usage_windows(&mut entry.windows);
                        snapshot.windows = entry.windows.clone();
                    } else {
                        entry.windows = snapshot.windows.clone();
                        usage::sort_usage_windows(&mut entry.windows);
                    }
                }
                _ => {}
            }
        }
        Ok(ProbeOutcome { probe, usage })
    }

    async fn generate_text(
        &self,
        target: &ProviderTarget,
        mut request: goat2_engine_api::TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        request.model = resolve_instance_model_id(
            &self.model_routes,
            target.instance_id.as_str(),
            &request.model,
        );
        crate::text_generation::generate(&self.options, target, request).await
    }

    /// v1 Claude setup: GOAT signs in through the Claude CLI; it does not install it.
    fn setup(&self) -> goat2_contracts::ProviderSetup {
        goat2_contracts::ProviderSetup {
            can_authenticate: cfg!(unix),
            can_install: false,
            documentation_url: None,
        }
    }

    async fn auth_methods(
        &self,
        _target: &ProviderTarget,
    ) -> Result<Vec<goat2_contracts::ProviderAuthMethod>, EngineError> {
        Ok(crate::auth::methods())
    }

    async fn auth_start(
        &self,
        target: &ProviderTarget,
        method_id: Option<String>,
        updates: tokio::sync::mpsc::UnboundedSender<goat2_contracts::ProviderAuthState>,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        let (launch, _) = instance_launch(&self.options.launch, Some(target));
        self.auth.start(launch, target, method_id, updates).await
    }

    async fn auth_respond(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: goat2_contracts::ProviderAuthResponse,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        self.auth.respond(target, flow_id, interaction_id, response)
    }

    async fn auth_cancel(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        self.auth.cancel(target, flow_id)
    }

    async fn auth_logout(
        &self,
        target: &ProviderTarget,
    ) -> Result<goat2_contracts::ProviderAuthState, EngineError> {
        if let Ok(mut cache) = self.usage_cache.lock() {
            cache.remove(target.instance_id.as_str());
        }
        if let Ok(mut route_map) = self.model_routes.lock() {
            route_map.remove(target.instance_id.as_str());
        }
        let (launch, _) = instance_launch(&self.options.launch, Some(target));
        self.auth.logout(&launch, target).await
    }
}

/// Launch options for a provider instance: its launch spec over the driver's options, then its
/// Claude home as `CLAUDE_CONFIG_DIR` (v1 `makeClaudeEnvironment`, ClaudeHome.ts:33-46: a set
/// home beats an inherited `CLAUDE_CONFIG_DIR`; `HOME` is left alone so macOS Keychain sign-in
/// keeps working). The home is the one the person set for the instance (`shared_home`, v1
/// `homePath`), else the host's private folder for a non-default instance (`home`); with
/// neither, the environment decides. Returns whether the home came from the target, whose path
/// is then kept out of every message the driver hands out (host rule: home paths are never
/// stored or logged).
pub fn instance_launch(
    base: &LaunchOptions,
    target: Option<&ProviderTarget>,
) -> (LaunchOptions, bool) {
    let mut launch = base.clone();
    let Some(target) = target else {
        return (launch, false);
    };
    if let Some(spec) = &target.launch {
        if let Some(binary) = &spec.binary {
            launch.binary = binary.clone();
        }
        launch.launch_args.extend(spec.args.iter().cloned());
        launch
            .env
            .extend(spec.env.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    let home = [&target.shared_home, &target.home]
        .into_iter()
        .flatten()
        .find(|path| !path.as_os_str().is_empty());
    match home {
        Some(home) => {
            launch.env.push((
                "CLAUDE_CONFIG_DIR".to_string(),
                home.to_string_lossy().into_owned(),
            ));
            (launch, true)
        }
        None => (launch, false),
    }
}

/// One live question, approval, or MCP elicitation from the CLI, keyed by request id.
#[derive(Debug, Clone)]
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
    /// The root message whose usage the meter follows and its usage so far (v1 `streamUsage`);
    /// the usage is cleared by a compaction.
    stream_usage: Option<(String, Option<Value>)>,
    /// The last context measurement emitted (v1 `lastContextUsage`).
    last_usage: Option<UsageSample>,
    /// Where Claude compacts for this turn's model (v1 `autoCompactWindow`).
    auto_compact_window: Option<u64>,
    /// Claude's result, held while the answer to an interrupt of this turn is pending; that
    /// answer decides whether the result is a completion or the interrupt.
    held_for_interrupt: Option<Value>,
    saw_text: bool,
    auth_failure: bool,
    usage_limit: bool,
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
            stream_usage: None,
            last_usage: None,
            auto_compact_window,
            held_for_interrupt: None,
            saw_text: false,
            auth_failure: false,
            usage_limit: false,
            held_result: None,
            absorbed_result: false,
            prompt_started: prompt_uuid.is_none(),
            prompt_uuid,
            run_id,
            started_reported: false,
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
}

const MAX_SUBAGENT_TRACES: usize = 256;
const MAX_SUBAGENT_STEPS: usize = 128;

#[derive(Debug, Clone)]
struct SubagentTraceStep {
    kind: goat2_contracts::SubagentStepKind,
    at_ms: i64,
    model: Option<String>,
    text: Option<String>,
    tools: Vec<String>,
    error: bool,
}

#[derive(Debug, Clone)]
struct SubagentTrace {
    started_ms: i64,
    last_ms: i64,
    model: Option<String>,
    result: Option<String>,
    steps: Vec<SubagentTraceStep>,
    truncated: bool,
}

fn sanitize_subagent_name(raw: &str, max_utf16: usize) -> Option<String> {
    let mut out = String::new();
    let mut used = 0usize;
    let mut last_space = false;
    for ch in raw.chars() {
        let mapped = if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}') {
            ' '
        } else {
            ch
        };
        if mapped.is_whitespace() {
            if out.is_empty() || last_space {
                continue;
            }
            if used + 1 > max_utf16 {
                break;
            }
            out.push(' ');
            used += 1;
            last_space = true;
        } else {
            let w = mapped.len_utf16();
            if used + w > max_utf16 {
                break;
            }
            out.push(mapped);
            used += w;
            last_space = false;
        }
    }
    let trimmed = out.trim().to_owned();
    (!trimmed.is_empty() && trimmed.encode_utf16().count() <= max_utf16).then_some(trimmed)
}

fn cut_subagent_step_text(text: &str) -> (String, bool) {
    let max = goat2_contracts::limits::SUBAGENT_STEP_TEXT_MAX_UTF16;
    if text.encode_utf16().count() <= max {
        return (text.to_owned(), false);
    }
    let marker = goat2_contracts::limits::TOOL_OUTPUT_TRUNCATED_MARKER;
    let budget = max.saturating_sub(marker.encode_utf16().count());
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let w = ch.len_utf16();
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push_str(marker);
    (out, true)
}

impl SubagentTrace {
    fn new(started_ms: i64, model: Option<String>, prompt: Option<&str>) -> Self {
        let mut steps = Vec::new();
        let mut truncated = false;
        if let Some(prompt) = prompt.map(str::trim).filter(|p| !p.is_empty()) {
            let (text, cut) = cut_subagent_step_text(prompt);
            truncated |= cut;
            steps.push(SubagentTraceStep {
                kind: goat2_contracts::SubagentStepKind::Input,
                at_ms: started_ms,
                model: None,
                text: Some(text),
                tools: Vec::new(),
                error: false,
            });
        }
        Self {
            started_ms,
            last_ms: started_ms,
            model,
            result: None,
            steps,
            truncated,
        }
    }

    fn push_step(&mut self, step: SubagentTraceStep) {
        self.last_ms = self.last_ms.max(step.at_ms);
        if self.steps.len() >= MAX_SUBAGENT_STEPS {
            self.steps.remove(0);
            self.truncated = true;
        }
        self.steps.push(step);
    }

    fn to_detail(&self, scrub: &dyn Fn(&str) -> String) -> goat2_engine_api::SubagentDetail {
        use goat2_contracts::{
            SubagentActivity, SubagentStep, limits::SUBAGENT_ACTIVITY_MAX_BYTES,
        };
        let mut total = 32usize;
        let mut steps = Vec::new();
        let mut truncated = self.truncated;
        for step in self.steps.iter().rev() {
            let text = step.text.as_deref().map(|t| {
                let s = scrub(t);
                let (bounded, cut) = cut_subagent_step_text(&s);
                if cut {
                    truncated = true;
                }
                bounded
            });
            let tools: Vec<String> = step
                .tools
                .iter()
                .take(16)
                .filter_map(|t| sanitize_subagent_name(&scrub(t), 200))
                .collect();
            let at = serde_json::from_value(Value::String(util::rfc3339_ms(step.at_ms))).ok();
            let kept = SubagentStep {
                kind: step.kind.clone(),
                at,
                model: step
                    .model
                    .as_deref()
                    .and_then(|m| sanitize_subagent_name(m, 200)),
                text,
                tools: (!tools.is_empty()).then_some(tools),
                error: step.error.then_some(true),
            };
            let Ok(bytes) = serde_json::to_vec(&kept) else {
                truncated = true;
                continue;
            };
            if total + bytes.len() + 1 > SUBAGENT_ACTIVITY_MAX_BYTES {
                truncated = true;
                break;
            }
            total += bytes.len() + 1;
            steps.push(kept);
        }
        if steps.len() < self.steps.len() {
            truncated = true;
        }
        steps.reverse();
        let duration_ms =
            (self.last_ms > self.started_ms).then(|| (self.last_ms - self.started_ms) as u64);
        goat2_engine_api::SubagentDetail {
            activity: SubagentActivity { steps, truncated },
            result: self.result.as_deref().map(scrub),
            model: self
                .model
                .as_deref()
                .and_then(|m| sanitize_subagent_name(m, 200)),
            duration_ms,
        }
    }
}

struct Process {
    child: ChildProcess,
    generation: u64,
}

/// The stderr tail of one process generation and the signal that it is complete.
type StderrSource = (
    u64,
    Arc<Mutex<StderrTail>>,
    tokio::sync::watch::Receiver<bool>,
);

/// How long an exit waits for Claude's last stderr lines before it is reported.
const STDERR_DRAIN: Duration = Duration::from_millis(500);

/// A stdin line for the writer task.
struct Outgoing {
    line: String,
    /// For frames whose delivery matters: who to tell once it was written.
    ack: Option<oneshot::Sender<Result<(), WriteError>>>,
    /// P0-01.8: a line that carries GOAT memory is written only under a permit of this gate.
    gate: Option<Arc<dyn SendGate>>,
}

/// Why a line was not written.
enum WriteError {
    /// Its gate refused it: nothing was written.
    Refused,
    /// The writer ended (the process is being replaced or stopped) before this gated line got
    /// its permit: nothing was written.
    Closed,
    /// The write failed: Claude stopped reading its input.
    Failed(String),
}

/// How a frame that needs delivery fared.
enum Delivery {
    Written,
    NotRunning,
    /// Its [SendGate] refused it: nothing was written.
    Refused,
    Failed(String),
}

type Acquiring =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<SendPermit, SendRefused>> + Send>>;

/// The writer task of one process generation: writes each line, a newline and a flush, in order.
/// Gated lines (P0-01.8) wait for their permit one at a time, in their own order, while ungated
/// lines keep being written (a control answer, an interrupt or a steer never waits for a memory
/// pause). A permitted line is written only if its caller still waits for it, under the permit,
/// which is dropped right after the flush and before the caller hears of it. A refused line is
/// never written. A line already being written finishes before the next one starts: a pipe takes
/// one line at a time.
///
/// Order: an ungated line queued after a gated one can be written before it. That is safe because
/// no ungated line refers to a turn whose user frame is unwritten: the host calls start_turn,
/// steer, interrupt and answer_request one at a time, and `stop_gate` keeps an interrupt and a
/// configuration change out of a turn start, so what passes a waiting line is the driver's own
/// answer to a control request Claude sent, a keep-alive or a control withdrawal.
///
/// Returns why a write failed (the process is then closed); None when every sender is gone (the
/// process is being replaced or stopped).
async fn write_lines<W: AsyncWrite + Unpin>(
    mut stdin: W,
    mut rx: mpsc::UnboundedReceiver<Outgoing>,
    hook: Option<WriteHook>,
) -> Option<String> {
    let mut gated: VecDeque<Outgoing> = VecDeque::new();
    let mut acquiring: Option<Acquiring> = None;
    let failure = loop {
        if acquiring.is_none()
            && let Some(gate) = gated.front().and_then(|next| next.gate.clone())
        {
            acquiring = Some(Box::pin(async move { gate.acquire().await }));
        }
        tokio::select! {
            biased;
            out = rx.recv() => match out {
                Some(out) if out.gate.is_some() => gated.push_back(out),
                Some(out) => {
                    if let Err(reason) = write_line(&mut stdin, out, None, hook.as_ref()).await {
                        break Some(reason);
                    }
                }
                None => break None,
            },
            permit = async {
                match acquiring.as_mut() {
                    Some(acquire) => acquire.await,
                    None => std::future::pending().await,
                }
            } => {
                acquiring = None;
                let Some(out) = gated.pop_front() else {
                    continue;
                };
                match permit {
                    // The caller stopped waiting: a line nobody waits for is not written.
                    Ok(permit) if out.ack.as_ref().is_some_and(oneshot::Sender::is_closed) => {
                        drop(permit);
                    }
                    Ok(permit) => {
                        if let Err(reason) =
                            write_line(&mut stdin, out, Some(permit), hook.as_ref()).await
                        {
                            break Some(reason);
                        }
                    }
                    Err(SendRefused) => {
                        if let Some(ack) = out.ack {
                            let _ = ack.send(Err(WriteError::Refused));
                        }
                    }
                }
            }
        }
    };
    drop(acquiring);
    // Gated lines still waiting for a permit were never written.
    for out in gated {
        if let Some(ack) = out.ack {
            let _ = ack.send(Err(WriteError::Closed));
        }
    }
    if let Some(reason) = &failure {
        rx.close();
        while let Some(out) = rx.recv().await {
            if let Some(ack) = out.ack {
                let error = match out.gate {
                    Some(_) => WriteError::Closed,
                    None => WriteError::Failed(reason.clone()),
                };
                let _ = ack.send(Err(error));
            }
        }
    }
    failure
}

/// Write one line, a newline and a flush. `permit` (a gated line's) is held across them only:
/// dropped after the flush, before the caller is told, never across a reply.
async fn write_line<W: AsyncWrite + Unpin>(
    stdin: &mut W,
    out: Outgoing,
    permit: Option<SendPermit>,
    hook: Option<&WriteHook>,
) -> Result<(), String> {
    let written = async {
        stdin.write_all(out.line.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await
    }
    .await;
    match written {
        Ok(()) => {
            // A test seam (None in production); it runs before the permit is dropped, so tests
            // can see that a gated line was written under its permit.
            if let Some(hook) = hook {
                hook(&out.line);
            }
            drop(permit);
            if let Some(ack) = out.ack {
                let _ = ack.send(Ok(()));
            }
            Ok(())
        }
        Err(error) => {
            drop(permit);
            let reason = format!("Claude stopped reading its input: {error}");
            if let Some(ack) = out.ack {
                let _ = ack.send(Err(WriteError::Failed(reason.clone())));
            }
            Err(reason)
        }
    }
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
    extra_secret_needles: Vec<String>,
    tool_redaction: ToolRedaction,
    append_system_prompt: Option<String>,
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
        Ok(self.inner.redact_control_response(response))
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

async fn start_session(
    options: ClaudeEngineOptions,
    spec: SessionSpec,
    usage_cache: ClaudeUsageCache,
    model_routes: ClaudeModelRoutes,
    session_gate: Option<Arc<dyn SendGate>>,
) -> Result<EngineHandle, EngineError> {
    let (session, events, engine_ref) =
        start_session_parts(options, spec, usage_cache, model_routes, session_gate).await?;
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
    session_gate: Option<Arc<dyn SendGate>>,
) -> Result<
    (
        ClaudeSession,
        mpsc::UnboundedReceiver<EngineEvent>,
        EngineRef,
    ),
    EngineError,
> {
    let (mut launch, home_from_instance) = instance_launch(&options.launch, spec.instance.as_ref());
    // Host-resolved allowlisted skill/capability env vars go before instance overrides so an
    // explicit instance env still wins if configured, while secrets are never passed.
    let skill_env = spec.skills.safe_env();
    if !skill_env.is_empty() {
        launch.env.splice(0..0, skill_env);
    }
    // Expose readable host-resolved skill directories to Claude Code via `--add-dir`, and mark
    // EVERY added skill directory outside `cwd` as read-only so an agent cannot silently mutate
    // host-global or user-global skills in AutoAcceptEdits/Auto modes (consistent with
    // `options.attachments_dir` below).
    let cwd_path = std::path::Path::new(&spec.engine.cwd);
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
    // v1 order: the cwd, the attachments folder, then the launch arguments' own folders.
    if let Some(dir) = options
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
    let permission_mode = PermissionMode::for_runtime_mode(spec.engine.runtime_mode);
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
        subagent_limit: spec.native_subagent_limit,
        external_mcp_servers: spec.external_mcp_servers.clone(),
        extra_secret_needles,
        tool_redaction,
        home_from_instance,
        usage_cache,
        model_routes,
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
            live_subagent_tasks: std::collections::BTreeSet::new(),
            finished_subagent_tasks: std::collections::BTreeSet::new(),
            subagent_traces: HashMap::new(),
            ordinal: 0,
            exited: false,
            shutting_down: false,
            stopping: false,
            interrupt_request: None,
            last_finished: None,
            exit_hint: None,
            wake: None,
            replaying: false,
            launch_settings: Map::new(),
            prompt_effort: None,
            reported_windows: HashMap::new(),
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

impl Inner {
    /// An environment variable as the CLI sees it: the instance env over the inherited one.
    fn launch_env(&self, name: &str) -> Option<String> {
        self.launch
            .env
            .iter()
            .rev()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
            .or_else(|| std::env::var(name).ok())
    }

    /// Where Claude compacts for the current model (v1 resolveAutoCompactWindow, per turn).
    fn auto_compact_window(&self) -> Option<u64> {
        let (model, launch_settings) = {
            let state = self.state.lock().ok()?;
            (
                state.model.api_model_id.clone(),
                state.launch_settings.clone(),
            )
        };
        let config_dir = self
            .launch_env("CLAUDE_CONFIG_DIR")
            .filter(|dir| !dir.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude")))?;
        let files = usage::settings_files(&self.cwd, &config_dir);
        usage::resolve_auto_compact_window(&model, &launch_settings, &files, &|name| {
            self.launch_env(name)
        })
    }

    fn redact_secrets(&self, text: &str) -> String {
        util::redact_secrets_with_extra(text, &self.mcp_token, &self.extra_secret_needles)
    }

    /// Scrubs session secrets and shared credential rules over every string and object key of a
    /// JSON value (including credential-named JSON keys).
    fn redact_value(&self, mut value: Value) -> Value {
        self.tool_redaction.scrub_output_value(&mut value);
        value
    }

    /// Redacts a control-channel JSON response while preserving numeric/boolean metrics whose
    /// keys happen to contain `"token"` (e.g. `rawMaxTokens`, `totalTokens` in `get_context_usage`),
    /// while scrubbing secret-named strings/objects/arrays (`credentials`, `authToken`, `token`,
    /// `apiKey`, etc.), secret-bearing map keys (kept apart via `insert_apart`), and every nested
    /// string value through both session secrets and shared redaction rules.
    fn redact_control_response(&self, value: Value) -> Value {
        match value {
            Value::String(text) => {
                let scrubbed = self.tool_redaction.scrub_output_text(&text);
                Value::String(self.redact_secrets(&scrubbed))
            }
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(|item| self.redact_control_response(item))
                    .collect(),
            ),
            Value::Object(map) => {
                let mut out = Map::with_capacity(map.len());
                for (key, val) in map {
                    let next = if goat2_secret_redaction::is_secret_name(&key)
                        && !val.is_null()
                        && !val.is_number()
                        && !val.is_boolean()
                    {
                        Value::from(goat2_secret_redaction::replacement())
                    } else {
                        self.redact_control_response(val)
                    };
                    let clean_key =
                        self.redact_secrets(&self.tool_redaction.scrub_output_text(&key));
                    goat2_secret_redaction::insert_apart(&mut out, clean_key, next);
                }
                Value::Object(out)
            }
            scalar => scalar,
        }
    }

    /// Every reason that leaves the driver is redacted: Claude's errors can echo request headers.
    fn emit(&self, mut event: EngineEvent) {
        let redact = |text: &mut String| *text = self.redact_secrets(text);
        match &mut event {
            EngineEvent::TurnFinished {
                outcome: TurnOutcome::Failed { reason },
                ..
            }
            | EngineEvent::Exited { reason }
            | EngineEvent::SteerUpdated {
                status: SteerStatus::Cancelled { reason },
                ..
            } => redact(reason),
            EngineEvent::AuthRequired { message, .. } => redact(message),
            EngineEvent::ProviderRetry { failure, .. } => {
                redact(&mut failure.message);
                if let Some(code) = failure.code.as_mut() {
                    redact(code);
                }
            }
            _ => {}
        }
        let _ = self.events.send(event);
    }

    fn write(&self, frame: &Value) -> bool {
        let writer = self.writer.lock().map(|w| w.clone()).ok().flatten();
        match writer {
            Some(tx) => tx
                .send(Outgoing {
                    line: frame.to_string(),
                    ack: None,
                    gate: None,
                })
                .is_ok(),
            None => false,
        }
    }

    /// Write a frame and wait until it is on Claude's stdin (or the write failed).
    async fn deliver(&self, frame: &Value) -> Delivery {
        self.deliver_gated(frame, None).await
    }

    /// [Self::deliver]; with a gate (P0-01.8) the writer writes the frame only under a permit of
    /// it, and a refusal writes nothing ([Delivery::Refused]).
    async fn deliver_gated(&self, frame: &Value, gate: Option<Arc<dyn SendGate>>) -> Delivery {
        let writer = self.writer.lock().map(|w| w.clone()).ok().flatten();
        let Some(tx) = writer else {
            return Delivery::NotRunning;
        };
        let (ack, written) = oneshot::channel();
        let line = Outgoing {
            line: frame.to_string(),
            ack: Some(ack),
            gate,
        };
        let queued = tx.send(line).is_ok();
        // Only the session holds the writer from here: a stop or a reopen that takes it ends the
        // writer task even while this line waits for its permit (it is then never written and
        // answers Closed), instead of keeping the old CLI's input open until the permit comes.
        drop(tx);
        if !queued {
            return Delivery::NotRunning;
        }
        match written.await {
            Ok(Ok(())) => Delivery::Written,
            Ok(Err(WriteError::Refused)) => Delivery::Refused,
            Ok(Err(WriteError::Closed)) => Delivery::NotRunning,
            Ok(Err(WriteError::Failed(error))) => Delivery::Failed(error),
            Err(_) => Delivery::Failed("Claude's input closed before the write".into()),
        }
    }

    fn request_id(&self) -> String {
        let n = self.next_request.fetch_add(1, Ordering::Relaxed) + 1;
        let tag = &util::uuid()[..8];
        format!("req_{n}_{tag}")
    }

    /// Send a control request and wait for its answer (R9-R11). A timed-out request is withdrawn
    /// with `control_cancel_request` (R13).
    async fn control(&self, request: Value, timeout: Duration) -> Result<Value, String> {
        let id = self.request_id();
        self.control_with_id(id, request, timeout).await
    }

    async fn control_with_id(
        &self,
        id: String,
        request: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        self.control_on(id, request, timeout, None).await
    }

    /// [Self::control] whose request carries GOAT memory (P0-01.8): with a gate it is written only
    /// under a permit, and a refusal (nothing written) is [SEND_REFUSED_MEMORY_WITHDRAWN].
    async fn control_gated(
        &self,
        request: Value,
        timeout: Duration,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<Value, String> {
        let id = self.request_id();
        self.control_on(id, request, timeout, gate).await
    }

    async fn control_on(
        &self,
        id: String,
        request: Value,
        timeout: Duration,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<Value, String> {
        let subtype = request
            .get("subtype")
            .and_then(Value::as_str)
            .unwrap_or("control")
            .to_string();
        let (tx, rx) = oneshot::channel();
        if let Ok(mut controls) = self.controls.lock() {
            controls.insert(id.clone(), tx);
        }
        let frame = protocol::control_request(&id, request);
        let sent = match gate {
            None if self.write(&frame) => Ok(()),
            None => Err("Claude is not running".to_string()),
            // The deadline below starts once the request is written: a gate wait is bounded by
            // the host (the memory pause bound).
            Some(gate) => match self.deliver_gated(&frame, Some(gate)).await {
                Delivery::Written => Ok(()),
                Delivery::Refused => Err(SEND_REFUSED_MEMORY_WITHDRAWN.to_string()),
                Delivery::NotRunning => Err("Claude is not running".to_string()),
                Delivery::Failed(reason) => Err(reason),
            },
        };
        if let Err(error) = sent {
            if let Ok(mut controls) = self.controls.lock() {
                controls.remove(&id);
            }
            return Err(error);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result.map_err(|error| self.redact_secrets(&error)),
            Ok(Err(_)) => Err("Claude exited before answering".to_string()),
            Err(_) => {
                if let Ok(mut controls) = self.controls.lock() {
                    controls.remove(&id);
                }
                self.write(&json!({"type": "control_cancel_request", "request_id": id}));
                Err(format!("Control request timeout: {subtype}"))
            }
        }
    }

    /// Start (or restart) the CLI, initialize it and attach the GOAT MCP server.
    async fn spawn(
        self: &Arc<Self>,
        identity: &SessionIdentity,
        model: &CompiledModel,
        permission_mode: PermissionMode,
    ) -> Result<(), String> {
        if self.state.lock().map(|s| s.shutting_down).unwrap_or(true) {
            return Err("Claude is shutting down".into());
        }
        // v1 reads the CLI version as each capped process opens (the binary can change); an older
        // or unreadable one ignores the cap, so the process opens without Agent instead
        // (ClaudeAdapterV2.ts:2213-2223, 8970-8974).
        let mut subagents = SubagentPolicy::for_limit(self.subagent_limit);
        if let SubagentPolicy::Cap(_) = subagents {
            let version = crate::probe::run_output(&self.launch, &["--version"])
                .await
                .ok()
                .filter(|(ok, _, _)| *ok)
                .and_then(|(_, stdout, stderr)| {
                    crate::probe::parse_version(&stdout)
                        .or_else(|| crate::probe::parse_version(&stderr))
                });
            if crate::launch::ignores_subagent_cap(version.as_deref()) {
                subagents = SubagentPolicy::Off;
            }
        }
        let (mut launch, folds, effective_mode) = build_launch(
            &self.launch,
            &LaunchRequest {
                cwd: &self.cwd,
                model,
                permission_mode,
                identity,
                mcp_url: Some(&self.mcp_url),
                subagents,
            },
        )?;
        // `#49350` parity: tag each spawned Claude CLI with a unique marker so detached
        // background jobs (`nohup`/`setsid`) are still swept if the CLI exits or stops.
        launch.detached_marker = Some(util::uuid());
        // P0-01.8: the session's instructions go out in `initialize` below, under the session's
        // gate; argv carries none of them. This check right before the spawn means a start or
        // reopen refused here starts no CLI at all. The permit is held across the spawn only and
        // dropped before anything awaits (a second permit is never asked for while one is held).
        let permit = match &self.session_gate {
            Some(gate) => Some(
                gate.acquire()
                    .await
                    .map_err(|SendRefused| SEND_REFUSED_MEMORY_WITHDRAWN.to_string())?,
            ),
            None => None,
        };
        let spawned = ChildProcess::spawn(&launch);
        drop(permit);
        let mut child = spawned.map_err(|error| {
            format!("could not start {}: {error}", self.launch.binary.display())
        })?;
        let stdin = child.take_stdin().ok_or("claude stdin unavailable")?;
        let stdout = child.take_stdout().ok_or("claude stdout unavailable")?;
        let generation = self.bump_generation();
        self.pgid.store(child.pid(), Ordering::SeqCst);
        if let Ok(mut stderr) = self.stderr.lock() {
            *stderr = Some((generation, child.stderr_handle(), child.stderr_closed()));
        }
        let (tx, rx) = mpsc::unbounded_channel::<Outgoing>();
        if let Ok(mut writer) = self.writer.lock() {
            *writer = Some(tx);
        }
        let owner: Weak<Self> = Arc::downgrade(self);
        let hook = self.options.write_hook.clone();
        tokio::spawn(async move {
            if let Some(reason) = write_lines(stdin, rx, hook).await
                && let Some(inner) = owner.upgrade()
            {
                inner.close_process(generation, reason).await;
            }
        });
        {
            // Checked under the process lock: either shutdown sees this process and ends it, or
            // this sees the shutdown and starts nothing.
            let mut slot = self.process.lock().await;
            let admitted = match self.state.lock() {
                Ok(mut state) if !state.shutting_down => {
                    state.permission_mode = effective_mode;
                    state.pinned_mode = folds.permission_mode;
                    state.launch_settings = folds.settings.clone();
                    state.model = model.clone();
                    state.exited = false;
                    state.background_commands.clear();
                    state.live_subagent_tasks.clear();
                    state.finished_subagent_tasks.clear();
                    state.stopping = false;
                    state.exit_hint = None;
                    true
                }
                _ => false,
            };
            if !admitted {
                if let Ok(mut writer) = self.writer.lock() {
                    writer.take();
                }
                child.shutdown().await;
                return Err("Claude is shutting down".into());
            }
            *slot = Some(Process { child, generation });
        }
        let reader = Arc::clone(self);
        tokio::spawn(async move {
            let result = read_bounded_lines(
                stdout,
                MAX_RECORD_BYTES,
                |line| {
                    if !line.trim().is_empty() {
                        reader.on_line(generation, line);
                    }
                },
                |dropped_bytes| {
                    tracing::warn!(
                        thread_id = ?reader.thread_id,
                        generation,
                        dropped_bytes,
                        max_bytes = MAX_RECORD_BYTES,
                        "discarded oversized Claude stdout line"
                    );
                },
            )
            .await;
            if let Err(error) = result {
                tracing::warn!(
                    thread_id = ?reader.thread_id,
                    generation,
                    error = %error,
                    "reading Claude stdout failed"
                );
            }
            reader.on_eof(generation).await;
        });

        let mut append: Vec<String> = Vec::new();
        append.extend(self.append_system_prompt.clone());
        append.extend(folds.append_system_prompt.iter().cloned());
        let mut initialize = Map::new();
        initialize.insert("subtype".into(), json!("initialize"));
        if !append.is_empty() {
            initialize.insert("appendSystemPrompt".into(), json!(append.join("\n\n")));
        }
        // P0-01.8: the request that carries the session's instructions (frozen memory included),
        // written only under a permit of the session's gate.
        self.control_gated(
            Value::Object(initialize),
            self.options.boot_timeout,
            self.session_gate.clone(),
        )
        .await
        .map_err(|error| {
            if is_send_refused(&error) {
                error
            } else {
                format!("Claude did not initialize: {error}")
            }
        })?;
        let (servers, requested) = build_mcp_set_servers_payload(
            &self.mcp_url,
            &self.mcp_token,
            self.options.mcp_tool_timeout_ms,
            &self.external_mcp_servers,
        );
        if !servers.is_empty() {
            // v1 (ClaudeAgentSdkQueryRunner.ts:609-625): servers Claude could not attach are
            // logged by name only, as errors can echo headers, and the session carries on; the
            // deadline fails the open. A Claude that is gone fails it too.
            // Only names GOAT registered are logged; any other key Claude reports (it could hold
            // header text) is counted, never printed.
            let mut unknown = 0usize;
            let failed: Vec<String> = match self
                .control(
                    json!({"subtype": "mcp_set_servers", "servers": servers}),
                    self.options.mcp_registration_timeout,
                )
                .await
            {
                Ok(response) => {
                    let keys: Vec<String> = response
                        .get("errors")
                        .and_then(Value::as_object)
                        .map(|errors| errors.keys().cloned().collect())
                        .unwrap_or_default();
                    let named: Vec<String> = keys
                        .iter()
                        .filter(|key| requested.iter().any(|r| r == key.as_str()))
                        .cloned()
                        .collect();
                    unknown = keys.len() - named.len();
                    named
                }
                Err(error) if error.starts_with("Control request timeout") => {
                    return Err(format!(
                        "Claude did not register the GOAT MCP server: {error}"
                    ));
                }
                Err(_)
                    if self.state.lock().map(|s| s.exited).unwrap_or(true)
                        || self.writer.lock().map(|w| w.is_none()).unwrap_or(true) =>
                {
                    return Err("Claude exited while registering the GOAT MCP server".into());
                }
                // Claude refused the request: every server counts as unavailable.
                Err(_) => requested.clone(),
            };
            if !failed.is_empty() || unknown > 0 {
                tracing::warn!(
                    thread_id = ?self.thread_id,
                    servers = ?failed,
                    unknown_servers = unknown,
                    "claude-mcp-servers-unavailable"
                );
            }
        }
        Ok(())
    }

    async fn kill_process(&self) {
        if let Ok(mut writer) = self.writer.lock() {
            writer.take();
        }
        if let Some(mut process) = self.process.lock().await.take() {
            process.child.shutdown().await;
        }
    }

    fn on_line(&self, generation: u64, line: &str) {
        if generation != self.generation.load(Ordering::SeqCst) {
            return;
        }
        if let Some(hook) = &self.options.frame_hook {
            hook(generation, line);
        }
        let _gate = self.frame_gate.lock();
        if generation != self.generation.load(Ordering::SeqCst) {
            return;
        }
        let Ok(frame) = protocol::parse_line(line) else {
            return;
        };
        match frame {
            Inbound::ControlResponse { request_id, result } => {
                // A refused interrupt is undone before any later frame is read, so the turn's own
                // result decides its outcome; a result held for this answer is applied now.
                if let Ok(mut state) = self.state.lock()
                    && let Some((id, turn_id)) = state.interrupt_request.take()
                {
                    if id != request_id {
                        state.interrupt_request = Some((id, turn_id));
                    } else if let Some(turn) = state.turn.as_mut()
                        && turn.id == turn_id
                    {
                        if result.is_err() {
                            turn.interrupted = false;
                        }
                        if let Some(held) = turn.held_for_interrupt.take() {
                            self.on_result(&mut state, &held);
                        }
                    }
                }
                let waiter = self
                    .controls
                    .lock()
                    .ok()
                    .and_then(|mut controls| controls.remove(&request_id));
                if let Some(waiter) = waiter {
                    let _ = waiter.send(result);
                }
            }
            Inbound::ControlRequest {
                request_id,
                request,
            } => self.on_control_request(&request_id, &request),
            Inbound::ControlCancel { request_id } => {
                let removed = self
                    .state
                    .lock()
                    .map(|mut state| state.pending.remove(&request_id).is_some())
                    .unwrap_or(false);
                if removed {
                    self.emit(EngineEvent::RequestClosed { key: request_id });
                }
            }
            Inbound::KeepAlive => {}
            Inbound::Message(message) => {
                if let Ok(mut state) = self.state.lock() {
                    self.on_message(&mut state, &message);
                }
            }
        }
    }

    async fn on_eof(&self, generation: u64) {
        if generation != self.generation.load(Ordering::SeqCst) {
            return;
        }
        let source = self.stderr.lock().ok().and_then(|s| {
            s.as_ref()
                .filter(|(g, _, _)| *g == generation)
                .map(|(_, tail, closed)| (Arc::clone(tail), closed.clone()))
        });
        let stderr = match source {
            Some((tail, mut closed)) => {
                // stdout and stderr close together; read the reason only once stderr is drained.
                let _ = tokio::time::timeout(STDERR_DRAIN, closed.wait_for(|done| *done)).await;
                tail.lock().map(|t| t.text()).unwrap_or_default()
            }
            None => String::new(),
        };
        let last = stderr
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or_default()
            .trim()
            .to_string();
        let reason = if last.is_empty() {
            "Claude exited".to_string()
        } else {
            format!(
                "Claude exited: {}",
                items::truncate(&self.redact_secrets(&last), 500)
            )
        };
        let exited = self.settle_exit(Some(generation), &reason);
        // Reap the leader and end its group before saying nothing more follows. A shutdown or
        // close holding the process finishes its own stop first.
        self.reap(generation).await;
        if let Some(reason) = exited {
            self.emit(EngineEvent::Exited { reason });
        }
    }

    /// The one exit settlement (idempotent): stop writing, fail waiting controls and steers,
    /// close open requests, settle the active turn and end retained background subagents.
    /// Returns the `Exited` reason when this call settled, None when the session had already.
    /// `generation` names the process whose exit this is; an older one never touches the
    /// session that replaced it. The check and every change happen under the state lock, which
    /// also guards each generation bump.
    fn settle_exit(&self, generation: Option<u64>, observed: &str) -> Option<String> {
        let mut state = self.state.lock().ok()?;
        if generation.is_some_and(|g| g != self.generation.load(Ordering::SeqCst)) {
            return None;
        }
        if let Ok(mut writer) = self.writer.lock() {
            writer.take();
        }
        if let Ok(mut controls) = self.controls.lock() {
            controls.clear();
        }
        if state.exited {
            return None;
        }
        state.exited = true;
        // Background commands and subagents die with the process.
        state.background_commands.clear();
        state.live_subagent_tasks.clear();
        state.finished_subagent_tasks.clear();
        let reason = if state.shutting_down {
            "shutdown".to_string()
        } else {
            state
                .exit_hint
                .clone()
                .unwrap_or_else(|| observed.to_string())
        };
        for (key, _) in state.pending.drain() {
            self.emit(EngineEvent::RequestClosed { key });
        }
        // A waiting steer has no verdict, and the exit does not show Claude left it unread: its
        // `steer` call answers Unknown. One whose write never landed answers from its failed
        // delivery (Declined when Claude was not running).
        state.steer_waiters.clear();
        // A wake the host has not run is gone with the process.
        if let Some(wake) = state.wake.take() {
            self.emit(EngineEvent::ContinuationWithdrawn { key: wake.key });
        }
        self.flush_text(&mut state, AssistantMessagePhase::Commentary);
        let stopping = state.stopping || state.shutting_down;
        if let Some(mut turn) = state.turn.take() {
            let tools_status = if turn.interrupted || stopping {
                TurnItemStatus::Interrupted
            } else {
                TurnItemStatus::Failed
            };
            self.end_open_tools(&mut state, &mut turn, tools_status);
            let steers = std::mem::take(&mut turn.steers);
            self.end_steers(&turn.id, steers, &mut state.steer_waiters, &reason);
            if turn.confirmed {
                let outcome = if turn.interrupted || stopping {
                    TurnOutcome::Interrupted
                } else {
                    TurnOutcome::Failed {
                        reason: reason.clone(),
                    }
                };
                self.emit(EngineEvent::TurnFinished {
                    turn_id: turn.id,
                    outcome,
                });
            }
        }
        let status = if stopping {
            TurnItemStatus::Interrupted
        } else {
            TurnItemStatus::Failed
        };
        let mut background: Vec<(String, BackgroundSubagent)> =
            state.async_subagents.drain().collect();
        background.sort_by(|a, b| a.0.cmp(&b.0));
        for (tool_use_id, subagent) in background {
            self.emit(EngineEvent::SubagentUpdate {
                turn_id: Some(subagent.turn_id.clone()),
                subagent_id: tool_use_id.clone(),
                status: status.clone(),
                title: None,
                progress: None,
            });
            let body = self.subagent_body(&mut state, &tool_use_id, &subagent.call, None);
            let item = self.item(
                &mut state,
                &subagent.turn_id,
                &tool_use_id,
                Some(&tool_use_id),
                status.clone(),
                body,
            );
            self.complete(&mut state, &subagent.turn_id, item, Some(&tool_use_id));
        }
        drop(state);
        self.settled.notify_waiters();
        self.lifecycle_known.notify_waiters();
        Some(reason)
    }

    /// A control request Claude never answered may or may not have taken effect, so the process
    /// state is unknown: end it (the host resumes the session in a known state).
    async fn abandon_if_unconfirmed(&self, error: &str) {
        if error.starts_with("Control request timeout") {
            let generation = self.generation.load(Ordering::SeqCst);
            self.close_process(
                generation,
                "Claude did not confirm a settings change, so the session was restarted".into(),
            )
            .await;
        }
    }

    /// Whether this CLI reports `command_lifecycle`, waiting (up to the steer deadline) for the
    /// first frame after the turn's prompt if it has not shown it yet. Unknown when the turn
    /// ends or the deadline passes first.
    async fn known_lifecycle(&self, turn_id: &str) -> Lifecycle {
        let decided = tokio::time::timeout(self.options.steer_ack_timeout, async {
            loop {
                let known = self.lifecycle_known.notified();
                tokio::pin!(known);
                known.as_mut().enable();
                let (lifecycle, active) = match self.state.lock() {
                    Ok(state) => (
                        state.lifecycle,
                        state.turn.as_ref().is_some_and(|t| t.id == turn_id),
                    ),
                    Err(_) => return Lifecycle::Unknown,
                };
                if lifecycle != Lifecycle::Unknown || !active {
                    return lifecycle;
                }
                known.await;
            }
        })
        .await;
        decided.unwrap_or(Lifecycle::Unknown)
    }

    /// Whether this live session still has process-bound background work running (`#49438` parity).
    fn has_pending_background_work(&self) -> bool {
        let Ok(state) = self.state.lock() else {
            return false;
        };
        !state.exited
            && (!state.async_subagents.is_empty()
                || !state.background_commands.is_empty()
                || !state.live_subagent_tasks.is_empty()
                || state.wake.is_some())
    }

    /// [Self::bump_generation], unless background work runs (then None, nothing changes).
    fn bump_generation_unless_background(&self) -> Option<u64> {
        let _gate = self.frame_gate.lock();
        let state = self.state.lock().ok()?;
        // A held wake is Claude's own turn after background work: a new process would lose it.
        if !state.async_subagents.is_empty()
            || !state.background_commands.is_empty()
            || !state.live_subagent_tasks.is_empty()
            || state.wake.is_some()
        {
            return None;
        }
        Some(self.generation.fetch_add(1, Ordering::SeqCst) + 1)
    }

    /// The next process generation, taken under the state lock so an exit settlement sees either
    /// the old generation with the old session or the new one.
    fn bump_generation(&self) -> u64 {
        let _gate = self.frame_gate.lock();
        let _state = self.state.lock();
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Wait for and end the process of `generation` (leader and group), if it is still held.
    async fn reap(&self, generation: u64) {
        let mut process = self.process.lock().await;
        if process.as_ref().is_some_and(|p| p.generation == generation)
            && let Some(mut process) = process.take()
        {
            process.child.shutdown().await;
        }
    }

    /// Stop the process of `generation` now (TERM, then KILL after the grace): a broken stdin, or
    /// the close after an interrupt (v1 `interruptUnlessClosed` closes the query). The reader's
    /// EOF then settles the session.
    async fn close_process(&self, generation: u64, reason: String) {
        {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            if generation != self.generation.load(Ordering::SeqCst) {
                return;
            }
            if state.exit_hint.is_none() {
                state.exit_hint = Some(reason);
            }
            if let Ok(mut writer) = self.writer.lock() {
                writer.take();
            }
        }
        let mut process = self.process.lock().await;
        if process.as_ref().is_some_and(|p| p.generation == generation)
            && let Some(mut process) = process.take()
        {
            process.child.terminate_group().await;
        }
    }

    fn item(
        &self,
        state: &mut State,
        turn_id: &str,
        id: &str,
        native_id: Option<&str>,
        status: TurnItemStatus,
        body: TurnItemBody,
    ) -> TurnItem {
        let now = util::now_rfc3339();
        state.ordinal += 1;
        TurnItem {
            id: ItemId::from(id),
            thread_id: self.thread_id.clone(),
            run_id: None,
            provider_thread_id: Some(state.session_id.clone()),
            provider_turn_id: Some(turn_id.to_string()),
            native_item_ref: Some(NativeItemRef {
                driver: DRIVER.to_string(),
                native_id: native_id.map(str::to_owned),
                strength: NativeRefStrength::Strong,
                fingerprint: None,
                ordinal: None,
            }),
            parent_item_id: None,
            ordinal: state.ordinal,
            status,
            title: None,
            started_at: None,
            completed_at: Some(now.clone()),
            updated_at: now,
            body,
        }
    }

    fn complete(&self, state: &mut State, turn_id: &str, item: TurnItem, native: Option<&str>) {
        let locator = native.map(|native| EngineItemLocator {
            turn_id: turn_id.to_string(),
            item_id: native.to_string(),
        });
        self.emit(EngineEvent::ItemCompleted {
            turn_id: turn_id.to_string(),
            item: Box::new(item),
            locator,
        });
        let _ = state;
    }

    /// Emit the held assistant text with this phase.
    fn flush_text(&self, state: &mut State, phase: AssistantMessagePhase) {
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        let Some((id, text)) = turn.held_text.take() else {
            return;
        };
        let turn_id = turn.id.clone();
        let item = self.item(
            state,
            &turn_id,
            &id,
            Some(&id),
            TurnItemStatus::Completed,
            TurnItemBody::AssistantMessage {
                phase: Some(phase),
                delivery: None,
                message_id: MessageId::from(id.as_str()),
                text,
                attachments: None,
                streaming: false,
            },
        );
        self.complete(state, &turn_id, item, Some(&id));
    }

    fn on_message(&self, state: &mut State, message: &Value) {
        let kind = message.get("type").and_then(Value::as_str).unwrap_or("");
        // A lifecycle-capable CLI answers the root prompt with `command_lifecycle` before anything
        // else (2.1.332 capture: queued, started, then system:init). Any other first frame after a
        // prompt means this CLI never reports it; steers then are declined (see `steer`).
        // Only frames of the turn itself decide it: a late background-task notification or control
        // traffic from before the prompt was read says nothing about lifecycle support.
        if state.lifecycle == Lifecycle::Unknown && state.turn.is_some() && !state.replaying {
            let subtype = message.get("subtype").and_then(Value::as_str);
            let decided = match kind {
                "command_lifecycle" => Some(Lifecycle::Reported),
                "system" if subtype == Some("init") => Some(Lifecycle::Absent),
                "assistant" | "stream_event" | "result"
                    if protocol::parent_tool_use_id(message).is_none() =>
                {
                    Some(Lifecycle::Absent)
                }
                _ => None,
            };
            if let Some(decided) = decided {
                state.lifecycle = decided;
                self.lifecycle_known.notify_waiters();
            }
        }
        if let Some(session_id) = message.get("session_id").and_then(Value::as_str)
            && !session_id.is_empty()
            && kind == "system"
        {
            state.session_id = session_id.to_string();
        }
        if state.turn.is_none() && self.buffer_wake(state, kind, message) {
            return;
        }
        if Self::is_turn_frame(state, kind, message) {
            self.report_turn_started(state);
        }
        // A uuid echo of the turn's own prompt shows Claude started it.
        if let Some(turn) = state.turn.as_mut()
            && let Some(prompt) = turn.prompt_uuid.as_deref()
            && protocol::echoed_prompt_uuids(message)
                .iter()
                .any(|u| u == prompt)
        {
            turn.prompt_started = true;
        }
        match kind {
            "system" => self.on_system(state, message),
            "command_lifecycle" => self.on_lifecycle(state, message),
            "stream_event" if protocol::parent_tool_use_id(message).is_none() => {
                self.on_stream_event(state, message)
            }
            "assistant" if protocol::parent_tool_use_id(message).is_none() => {
                self.on_assistant(state, message)
            }
            "assistant" => {
                if let Some(parent_id) = protocol::parent_tool_use_id(message) {
                    self.on_subagent_assistant(state, parent_id, message);
                }
            }
            "user" if protocol::parent_tool_use_id(message).is_none() => {
                self.on_user(state, message)
            }
            "user" => {
                if let Some(parent_id) = protocol::parent_tool_use_id(message) {
                    self.on_subagent_user(state, parent_id, message);
                }
            }
            "result" if self.is_wake_result(state, message) => {
                // A background wake Claude ran inside this turn (before its queued prompt, or as a
                // task notification): its reply shows here as commentary and the turn waits for its
                // own result.
                self.flush_text(state, AssistantMessagePhase::Commentary);
            }
            "result" => {
                let held = self.hold_for_interrupt(state, message);
                if !held {
                    self.on_result(state, message)
                }
            }
            "rate_limit_event" => {
                if let Some(info) = message.get("rate_limit_info") {
                    let rejected = info.get("status").and_then(Value::as_str) == Some("rejected");
                    if rejected && let Some(turn) = state.turn.as_mut() {
                        turn.usage_limit = true;
                    }
                    let merged_windows = self.usage_cache.lock().ok().and_then(|mut cache| {
                        let entry = cache.entry(self.provider_instance_id.clone()).or_default();
                        let window = usage::claude_rate_limit_event_to_window(info, &entry.names)?;
                        usage::merge_usage_window(&mut entry.windows, window);
                        entry.last_live_ms = Some(util::now_ms());
                        Some(entry.windows.clone())
                    });
                    if let Some(windows) = merged_windows {
                        self.emit(EngineEvent::ProviderUsage {
                            usage: ProviderUsageSnapshot {
                                provider_instance_id: ProviderInstanceId::new(
                                    self.provider_instance_id.clone(),
                                ),
                                account_id: None,
                                checked_at: util::now_rfc3339(),
                                windows,
                                status: None,
                                status_detail: None,
                            },
                        });
                    }
                }
            }
            _ => {}
        }
        // Any frame echoing a steer's uuid shows Claude read it.
        let echoed = protocol::echoed_prompt_uuids(message);
        if !echoed.is_empty() {
            for uuid in echoed {
                self.mark_steer(state, &uuid, SteerPhase::Consumed);
            }
        }
    }

    /// Claude's verdict on a steer reached the driver. A steer whose `steer` call still waits is
    /// accepted here, in frame order, so its later outcome always goes out before its turn ends.
    fn mark_steer(&self, state: &mut State, uuid: &str, phase: SteerPhase) {
        let waiting = state.steer_waiters.contains_key(uuid);
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        let turn_id = turn.id.clone();
        let Some(steer) = turn.steers.get_mut(uuid) else {
            return;
        };
        if steer.phase == SteerPhase::Consumed {
            return;
        }
        if waiting {
            steer.accepted = true;
        }
        if phase == SteerPhase::Consumed {
            self.consume_steer(&turn_id, steer);
        } else {
            steer.phase = phase;
        }
        if let Some(waiter) = state.steer_waiters.remove(uuid) {
            let _ = waiter.send(Ok(()));
        }
    }

    /// Claude read the steer; an accepted one reports `Completed` once. Read is final.
    fn consume_steer(&self, turn_id: &str, steer: &mut Steer) {
        steer.phase = SteerPhase::Consumed;
        if steer.accepted && !steer.completed_sent {
            steer.completed_sent = true;
            self.emit(EngineEvent::SteerUpdated {
                turn_id: turn_id.to_string(),
                input_ids: steer.input_ids.clone(),
                status: SteerStatus::Completed,
            });
        }
    }

    /// Claude dropped a steer it had not read. An accepted one reports `Cancelled` (the host
    /// requeues its inputs); an unaccepted one is declined by its waiting `steer` call. A steer
    /// Claude already read stays read. True when an unread steer was dropped.
    fn drop_steer(&self, state: &mut State, uuid: &str, reason: &str) -> bool {
        let Some(turn) = state.turn.as_mut() else {
            return false;
        };
        let turn_id = turn.id.clone();
        if turn
            .steers
            .get(uuid)
            .is_none_or(|steer| steer.phase == SteerPhase::Consumed)
        {
            return false;
        }
        let Some(steer) = turn.steers.remove(uuid) else {
            return false;
        };
        if steer.accepted {
            self.emit(EngineEvent::SteerUpdated {
                turn_id,
                input_ids: steer.input_ids,
                status: SteerStatus::Cancelled {
                    reason: reason.to_string(),
                },
            });
        }
        true
    }

    /// The turn ended (v1 finalizeActiveTurn, ClaudeAdapterV2.ts:5296-5305): an accepted steer
    /// Claude has not read reports `Cancelled` (the host requeues it); a steer whose `steer` call
    /// still waits for a verdict is released without one (Unknown).
    fn end_steers(
        &self,
        turn_id: &str,
        steers: HashMap<String, Steer>,
        waiters: &mut HashMap<String, oneshot::Sender<Result<(), String>>>,
        reason: &str,
    ) {
        let mut steers: Vec<(String, Steer)> = steers.into_iter().collect();
        steers.sort_by(|a, b| a.0.cmp(&b.0));
        let why = format!("The turn ended before Claude read the message: {reason}");
        for (uuid, steer) in steers {
            if steer.accepted {
                if steer.phase != SteerPhase::Consumed {
                    let status = SteerStatus::Cancelled {
                        reason: why.clone(),
                    };
                    self.emit(EngineEvent::SteerUpdated {
                        turn_id: turn_id.to_string(),
                        input_ids: steer.input_ids,
                        status,
                    });
                }
            } else {
                // No verdict yet and Claude is still running: it has the message (or will once
                // the write lands) and may run it as its own prompt, so its `steer` call answers
                // Unknown. (An exit declines waiting steers before this, as nothing will run.)
                waiters.remove(&uuid);
            }
        }
    }

    /// `EngineEvent::TurnStarted` for the active turn, once, before any other event of it, when
    /// the host gave it a run and GOAT is not stopping it.
    fn report_turn_started(&self, state: &mut State) {
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        if turn.started_reported || turn.interrupted {
            return;
        }
        let Some(run_id) = turn.run_id.clone() else {
            return;
        };
        turn.started_reported = true;
        self.emit(EngineEvent::TurnStarted {
            run_id,
            turn: goat2_contracts::EngineTurnRef {
                driver: EngineDriver::ClaudeAgent,
                id: turn.id.clone(),
            },
        });
    }

    /// A frame of the active turn itself: its prompt's lifecycle, `system:init`, or a root
    /// assistant, stream, user or result frame (not background-task traffic of earlier turns).
    fn is_turn_frame(state: &State, kind: &str, message: &Value) -> bool {
        let Some(turn) = state.turn.as_ref() else {
            return false;
        };
        let root = protocol::parent_tool_use_id(message).is_none();
        match kind {
            "command_lifecycle" => {
                turn.prompt_uuid.is_some()
                    && message.get("command_uuid").and_then(Value::as_str)
                        == turn.prompt_uuid.as_deref()
            }
            "system" => message.get("subtype").and_then(Value::as_str) == Some("init"),
            "assistant" | "stream_event" | "user" | "result" => root,
            _ => false,
        }
    }

    /// A root frame while no GOAT turn runs: Claude began a turn of its own after background work
    /// finished (v1 wake turns). Its frames are held and offered to the host as a continuation;
    /// true when the frame was taken.
    fn buffer_wake(&self, state: &mut State, kind: &str, message: &Value) -> bool {
        if protocol::parent_tool_use_id(message).is_some() {
            return false;
        }
        let subtype = message.get("subtype").and_then(Value::as_str);
        let starts = matches!(kind, "assistant" | "stream_event")
            || (kind == "system" && subtype == Some("init"));
        let part = starts
            || kind == "result"
            || (kind == "system" && subtype == Some("compact_boundary"))
            || (kind == "user" && message.get("isReplay").and_then(Value::as_bool) != Some(true))
            || (kind == "rate_limit_event" && state.wake.is_some());
        if !part || state.exited || state.shutting_down {
            return false;
        }
        if state.wake.is_none() {
            if !starts {
                return false;
            }
            let key = format!("wake:{}", util::uuid());
            self.emit(EngineEvent::ContinuationRequested {
                key: key.clone(),
                text: WAKE_TEXT.to_string(),
            });
            state.wake = Some(Wake {
                key,
                frames: Vec::new(),
            });
        }
        if let Some(wake) = state.wake.as_mut() {
            wake.frames.push(message.clone());
        }
        true
    }

    /// Replays a held wake into the current turn. Folded into a turn GOAT started (`fold`), its
    /// result is left out: Claude runs that turn's prompt after it.
    fn replay_wake(&self, state: &mut State, wake: Wake, fold: bool) {
        state.replaying = true;
        for frame in &wake.frames {
            if fold && frame.get("type").and_then(Value::as_str) == Some("result") {
                continue;
            }
            self.on_message(state, frame);
        }
        state.replaying = false;
        if fold {
            self.flush_text(state, AssistantMessagePhase::Commentary);
        }
    }

    /// A result that belongs to a wake Claude ran inside this turn, on positive evidence only (v1
    /// isClaudeResultForOtherTurn, ClaudeAdapterV2.ts:1606-1621): it echoes prompt uuids none of
    /// which are this turn's prompt or steers, or, with no echo, its origin is not a person
    /// (`task-notification`). Only on a CLI that reports `command_lifecycle` (v1: prompt echo
    /// mode known).
    fn is_wake_result(&self, state: &State, message: &Value) -> bool {
        if state.lifecycle != Lifecycle::Reported {
            return false;
        }
        let Some(turn) = state.turn.as_ref() else {
            return false;
        };
        let Some(prompt) = turn.prompt_uuid.as_deref() else {
            return false;
        };
        if turn.interrupted {
            return false;
        }
        let echoed = protocol::echoed_prompt_uuids(message);
        if !echoed.is_empty() {
            return !echoed
                .iter()
                .any(|uuid| uuid == prompt || turn.steers.contains_key(uuid));
        }
        message
            .get("origin")
            .and_then(|origin| origin.get("kind"))
            .and_then(Value::as_str)
            .is_some_and(|kind| kind != "human")
    }

    fn on_lifecycle(&self, state: &mut State, message: &Value) {
        state.lifecycle = Lifecycle::Reported;
        let (Some(uuid), Some(phase)) = (
            message.get("command_uuid").and_then(Value::as_str),
            message.get("state").and_then(Value::as_str),
        ) else {
            return;
        };
        match phase {
            "queued" => self.mark_steer(state, uuid, SteerPhase::Queued),
            // v1 markSteersAccepted (ClaudeAdapterV2.ts:5241-5249): completed alone is no proof,
            // Claude also completes prompts it never started.
            "started" => {
                if let Some(turn) = state.turn.as_mut()
                    && turn.prompt_uuid.as_deref() == Some(uuid)
                {
                    turn.prompt_started = true;
                }
                self.mark_steer(state, uuid, SteerPhase::Consumed)
            }
            // v1 (ClaudeAdapterV2.ts:8154-8168): Claude completed this turn's prompt without ever
            // starting a turn for it (a prompt uuid it had recorded before); the turn fails rather
            // than waiting for a result that never comes.
            "completed"
                if state.turn.as_ref().is_some_and(|t| {
                    t.prompt_uuid.as_deref() == Some(uuid) && !t.prompt_started
                }) =>
            {
                let failure = json!({
                    "type": "result",
                    "subtype": "error_during_execution",
                    "is_error": true,
                    "errors": ["Claude acknowledged the message but never started a turn for it."],
                });
                self.finish(state, &failure);
            }
            "cancelled" | "discarded" | "refused" => {
                // v1 dropUnreadSteer: the steer never reached Claude.
                let dropped = self.drop_steer(state, uuid, &format!("Claude {phase} the message"));
                if dropped && let Some(waiter) = state.steer_waiters.remove(uuid) {
                    let _ = waiter.send(Err(format!("Claude {phase} the message")));
                }
                if dropped {
                    let release = state.turn.as_ref().is_some_and(|turn| {
                        turn.held_result.is_some() && !Self::steers_outstanding(turn)
                    });
                    if release
                        && let Some(result) = state.turn.as_mut().and_then(|t| t.held_result.take())
                        && !self.hold_for_interrupt(state, &result)
                    {
                        self.finish(state, &result);
                    }
                }
            }
            _ => {}
        }
    }

    /// While an interrupt of the active turn waits for Claude's answer, a result (new, or one held
    /// for a steer) waits for that answer too. True when it was held.
    fn hold_for_interrupt(&self, state: &mut State, result: &Value) -> bool {
        let awaiting = matches!(
            (&state.interrupt_request, state.turn.as_ref()),
            (Some((_, stopping)), Some(turn)) if *stopping == turn.id
        );
        if awaiting && let Some(turn) = state.turn.as_mut() {
            turn.held_for_interrupt = Some(result.clone());
        }
        awaiting
    }

    fn steers_outstanding(turn: &Turn) -> bool {
        turn.steers
            .values()
            .any(|steer| steer.phase != SteerPhase::Consumed)
    }

    fn on_system(&self, state: &mut State, message: &Value) {
        let subtype = message.get("subtype").and_then(Value::as_str).unwrap_or("");
        // A new CLI turn after a held or absorbed result is the queued steer running (v1 keeps the
        // steered turn open across Claude's own result, ClaudeSteerLifecycle.ts). Which steer runs
        // is told by its own `started` or echo (v1 markSteersAccepted).
        if subtype == "init"
            && let Some(turn) = state.turn.as_mut()
            && turn.absorbed_result
        {
            turn.absorbed_result = false;
            turn.held_result = None;
        }
        self.track_background_commands(state, subtype, message);
        match subtype {
            "task_started" | "task_progress" | "task_updated" | "task_notification" => {
                self.on_task(state, subtype, message)
            }
            "compact_boundary" => {
                let Some(turn_id) = state.turn.as_ref().map(|t| t.id.clone()) else {
                    return;
                };
                // Its usage and item belong to the active turn: announce the turn first.
                self.report_turn_started(state);
                let id = protocol::str_field(message, "uuid").unwrap_or_else(util::uuid);
                let metadata = message.get("compact_metadata");
                let before = metadata
                    .and_then(|m| m.get("pre_tokens"))
                    .and_then(Value::as_u64);
                let after = metadata
                    .and_then(|m| m.get("post_tokens"))
                    .and_then(Value::as_u64);
                // v1: a compaction resets the measurement to the compacted size.
                if let Some(turn) = state.turn.as_mut() {
                    if let Some((_, usage)) = turn.stream_usage.as_mut() {
                        *usage = None;
                    }
                    turn.last_usage = None;
                }
                if let Some(after) = after.filter(|tokens| *tokens > 0) {
                    self.emit_usage(state, UsageSample::Count(after), None);
                }
                let item = self.item(
                    state,
                    &turn_id,
                    &id,
                    Some(&id),
                    TurnItemStatus::Completed,
                    TurnItemBody::Compaction {
                        driver: Some(DRIVER.to_string()),
                        summary: None,
                        before_token_count: before,
                        after_token_count: after,
                    },
                );
                self.complete(state, &turn_id, item, Some(&id));
            }
            // Claude retries the API for the running turn (v1 ClaudeAdapterV2.ts:7119): the host
            // shows the wait and gives up when its budget runs out.
            "api_retry" => {
                let Some(turn_id) = state.turn.as_ref().map(|t| t.id.clone()) else {
                    return;
                };
                self.report_turn_started(state);
                let (failure, retry) = api_retry(message);
                self.emit(EngineEvent::ProviderRetry {
                    turn_id,
                    failure,
                    retry,
                });
            }
            _ => {}
        }
    }

    /// v1 applyBackgroundTaskRosterMessage (ClaudeAdapterV2.ts:6350-6440) for the opaque kind
    /// (`local_bash`, ClaudeBackgroundTasks.ts:6-13): a started task joins the roster unless it is
    /// explicitly foreground, a notification removes it, `background_tasks_changed` replaces it.
    fn track_background_commands(&self, state: &mut State, subtype: &str, message: &Value) {
        let is_command =
            |value: &Value| value.get("task_type").and_then(Value::as_str) == Some("local_bash");
        // Subagent liveness: local_agent tasks from task_started until a terminal update.
        let task_id = protocol::str_field(message, "task_id");
        if let Some(task_id) = &task_id {
            let terminal_update = subtype == "task_updated"
                && matches!(
                    message
                        .get("patch")
                        .and_then(|p| p.get("status"))
                        .and_then(Value::as_str),
                    Some("completed" | "failed" | "killed")
                );
            match subtype {
                "task_started"
                    if message.get("task_type").and_then(Value::as_str) == Some("local_agent")
                        && !state.finished_subagent_tasks.contains(task_id) =>
                {
                    state.live_subagent_tasks.insert(task_id.clone());
                }
                "task_notification" => {
                    state.live_subagent_tasks.remove(task_id);
                    state.finished_subagent_tasks.insert(task_id.clone());
                }
                _ if terminal_update => {
                    state.live_subagent_tasks.remove(task_id);
                    state.finished_subagent_tasks.insert(task_id.clone());
                }
                _ => {}
            }
        }
        match subtype {
            "task_started" if is_command(message) => {
                if message.get("is_backgrounded").and_then(Value::as_bool) == Some(false) {
                    return;
                }
                if let Some(task_id) = protocol::str_field(message, "task_id") {
                    state.background_commands.insert(task_id);
                }
            }
            "task_notification" => {
                if let Some(task_id) = protocol::str_field(message, "task_id") {
                    state.background_commands.remove(&task_id);
                }
            }
            "task_updated" => {
                if let Some(task_id) = protocol::str_field(message, "task_id") {
                    let patch = message.get("patch");
                    let terminal = matches!(
                        patch.and_then(|p| p.get("status")).and_then(Value::as_str),
                        Some("completed" | "failed" | "killed")
                    );
                    let backgrounded = patch
                        .and_then(|p| p.get("is_backgrounded"))
                        .and_then(Value::as_bool);
                    if terminal || backgrounded == Some(false) {
                        state.background_commands.remove(&task_id);
                    } else if backgrounded == Some(true) && is_command(message) {
                        state.background_commands.insert(task_id);
                    }
                }
            }
            "background_tasks_changed" => {
                let Some(tasks) = message.get("tasks").and_then(Value::as_array) else {
                    return;
                };
                state.background_commands = tasks
                    .iter()
                    .filter(|task| is_command(task))
                    .filter_map(|task| protocol::str_field(task, "task_id"))
                    .filter(|id| !id.is_empty())
                    .collect();
            }
            _ => {}
        }
    }

    /// Claude `task_*` frames for subagents (v1 `ClaudeAdapterV2.ts` task lifecycle; R32-R33).
    fn on_task(&self, state: &mut State, subtype: &str, message: &Value) {
        let Some(task_id) = protocol::str_field(message, "task_id") else {
            return;
        };
        let tool_use_id = protocol::str_field(message, "tool_use_id")
            .or_else(|| state.tasks.get(&task_id).cloned());
        let Some(tool_use_id) = tool_use_id else {
            return;
        };
        // Only Agent-tool tasks are subagents; shell and monitor tasks are not (v1
        // `isClaudeOpaqueBackgroundTaskType`).
        let is_subagent = state
            .turn
            .as_ref()
            .and_then(|turn| turn.tools.get(&tool_use_id))
            .map(|tool| items::is_subagent_tool(&tool.name))
            .unwrap_or(false)
            || state.async_subagents.contains_key(&tool_use_id)
            || state.tasks.contains_key(&task_id);
        if !is_subagent {
            return;
        }
        state.tasks.insert(task_id.clone(), tool_use_id.clone());
        // A background subagent belongs to the turn that started it, even when another turn (or
        // none) is active now.
        let turn_id = state
            .async_subagents
            .get(&tool_use_id)
            .map(|subagent| subagent.turn_id.clone())
            .or_else(|| state.turn.as_ref().map(|turn| turn.id.clone()));
        let description = protocol::str_field(message, "description");
        let status = match subtype {
            "task_notification" => match message.get("status").and_then(Value::as_str) {
                Some("completed") => TurnItemStatus::Completed,
                Some("failed") => TurnItemStatus::Failed,
                _ => TurnItemStatus::Cancelled,
            },
            "task_updated" => match message
                .get("patch")
                .and_then(|p| p.get("status"))
                .and_then(Value::as_str)
            {
                Some("completed") => TurnItemStatus::Completed,
                Some("failed") => TurnItemStatus::Failed,
                Some("killed") => TurnItemStatus::Cancelled,
                Some("pending") => TurnItemStatus::Pending,
                _ => TurnItemStatus::Running,
            },
            _ => TurnItemStatus::Running,
        };
        let progress = match subtype {
            "task_notification" => protocol::str_field(message, "summary"),
            "task_progress" => description.clone(),
            _ => None,
        };
        self.emit(EngineEvent::SubagentUpdate {
            turn_id: turn_id.clone(),
            subagent_id: tool_use_id.clone(),
            status: status.clone(),
            title: if subtype == "task_started" {
                description
            } else {
                None
            },
            progress: progress.clone(),
        });
        if subtype == "task_notification"
            && let Some(subagent) = state.async_subagents.remove(&tool_use_id)
        {
            let turn_id = subagent.turn_id;
            let body = self.subagent_body(state, &tool_use_id, &subagent.call, progress);
            let item = self.item(
                state,
                &turn_id,
                &tool_use_id,
                Some(&tool_use_id),
                status,
                body,
            );
            self.complete(state, &turn_id, item, Some(&tool_use_id));
        }
    }

    fn ensure_subagent_trace<'a>(
        state: &'a mut State,
        tool_use_id: &str,
        model: Option<String>,
        prompt: Option<&str>,
    ) -> &'a mut SubagentTrace {
        if !state.subagent_traces.contains_key(tool_use_id) {
            if state.subagent_traces.len() >= MAX_SUBAGENT_TRACES
                && let Some(oldest) = state
                    .subagent_traces
                    .iter()
                    .min_by_key(|(_, trace)| trace.started_ms)
                    .map(|(id, _)| id.clone())
            {
                state.subagent_traces.remove(&oldest);
            }
            state.subagent_traces.insert(
                tool_use_id.to_owned(),
                SubagentTrace::new(util::now_ms(), model.clone(), prompt),
            );
        }
        let trace = state
            .subagent_traces
            .get_mut(tool_use_id)
            .expect("inserted trace");
        if trace.model.is_none() && model.is_some() {
            trace.model = model;
        }
        trace
    }

    fn on_subagent_assistant(&self, state: &mut State, parent_id: &str, message: &Value) {
        let msg = message.get("message");
        let model = msg
            .and_then(|m| m.get("model"))
            .and_then(Value::as_str)
            .and_then(|m| sanitize_subagent_name(m, 200));
        let mut texts = Vec::new();
        let mut tools = Vec::new();
        if let Some(blocks) = msg.and_then(|m| m.get("content")).and_then(Value::as_array) {
            for block in blocks {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(t) = block
                            .get("text")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            texts.push(t.to_owned());
                        }
                    }
                    Some("tool_use") => {
                        if let Some(name) = block
                            .get("name")
                            .and_then(Value::as_str)
                            .and_then(|n| sanitize_subagent_name(n, 200))
                        {
                            tools.push(name);
                        }
                    }
                    _ => {}
                }
            }
        }
        let now = util::now_ms();
        let trace = Self::ensure_subagent_trace(state, parent_id, model.clone(), None);
        if let Some(m) = &model {
            trace.model = Some(m.clone());
        }
        let joined = texts.join("\n");
        if joined.is_empty() && tools.is_empty() {
            trace.last_ms = trace.last_ms.max(now);
            return;
        }
        let text = (!joined.is_empty()).then(|| {
            let (bounded, cut) = cut_subagent_step_text(&joined);
            if cut {
                trace.truncated = true;
            }
            bounded
        });
        let step_model = trace.model.clone();
        trace.push_step(SubagentTraceStep {
            kind: goat2_contracts::SubagentStepKind::Model,
            at_ms: now,
            model: step_model,
            text,
            tools,
            error: false,
        });
    }

    fn on_subagent_user(&self, state: &mut State, parent_id: &str, message: &Value) {
        let Some(blocks) = message
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
        else {
            return;
        };
        let now = util::now_ms();
        let trace = Self::ensure_subagent_trace(state, parent_id, None, None);
        for block in blocks {
            if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let is_error = block.get("is_error").and_then(Value::as_bool) == Some(true);
            let raw = block
                .get("content")
                .map(items::tool_result_text)
                .unwrap_or_default();
            let trimmed = raw.trim();
            if trimmed.is_empty() && !is_error {
                continue;
            }
            let text = (!trimmed.is_empty()).then(|| {
                let (bounded, cut) = cut_subagent_step_text(trimmed);
                if cut {
                    trace.truncated = true;
                }
                bounded
            });
            trace.push_step(SubagentTraceStep {
                kind: goat2_contracts::SubagentStepKind::ToolOutput,
                at_ms: now,
                model: None,
                text,
                tools: Vec::new(),
                error: is_error,
            });
        }
    }

    fn subagent_body(
        &self,
        state: &mut State,
        tool_use_id: &str,
        call: &ToolCall,
        result: Option<String>,
    ) -> TurnItemBody {
        let prompt = call
            .input
            .get("prompt")
            .or_else(|| call.input.get("description"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let input_model = call
            .input
            .get("model")
            .and_then(Value::as_str)
            .and_then(|m| sanitize_subagent_name(m, 200));
        let now = util::now_ms();
        let trace = Self::ensure_subagent_trace(
            state,
            tool_use_id,
            input_model.clone(),
            (!prompt.is_empty()).then_some(prompt.as_str()),
        );
        trace.last_ms = trace.last_ms.max(now);
        if result.is_some() {
            trace.result = result.clone();
        }
        let model = trace.model.clone().or(input_model);
        let duration_ms =
            (trace.last_ms > trace.started_ms).then(|| (trace.last_ms - trace.started_ms) as u64);
        TurnItemBody::Subagent {
            subagent_id: tool_use_id.to_string(),
            origin: SubagentOrigin::ProviderNative,
            driver: DRIVER.to_string(),
            provider_instance_id: self.provider_instance_id.clone(),
            child_thread_id: None,
            child_session_id: None,
            model,
            duration_ms,
            prompt,
            progress: call
                .input
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_owned),
            result,
        }
    }

    fn on_stream_event(&self, state: &mut State, message: &Value) {
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        let Some(event) = message.get("event") else {
            return;
        };
        match event.get("type").and_then(Value::as_str) {
            Some("message_start") => {
                let message_id = event
                    .get("message")
                    .and_then(|m| m.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                turn.stream_message = message_id.clone();
                // v1: message_start begins a new measurement.
                turn.last_usage = None;
                let usage = event
                    .get("message")
                    .and_then(|m| m.get("usage"))
                    .filter(|u| !u.is_null())
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                turn.stream_usage = Some((message_id.unwrap_or_default(), Some(usage.clone())));
                self.emit_usage(state, UsageSample::Message(usage), None);
            }
            Some("message_delta") => {
                let Some(delta) = event.get("usage").filter(|u| !u.is_null()) else {
                    return;
                };
                let Some((_, Some(current))) = turn.stream_usage.as_mut() else {
                    return;
                };
                *current = usage::merge_stream_usage(current, delta);
                let merged = current.clone();
                self.emit_usage(state, UsageSample::Message(merged), None);
            }
            Some("content_block_delta") => {
                let delta = event.get("delta");
                let (kind, field) = match delta.and_then(|d| d.get("type")).and_then(Value::as_str)
                {
                    Some("text_delta") => (ContentStreamKind::AssistantText, "text"),
                    // v1 reasoningDeltas (ClaudeAdapterV2.ts:6809-6820): thinking streams live on
                    // the reasoning item's id; the snapshot completes it under the same id.
                    Some("thinking_delta") => (ContentStreamKind::ReasoningText, "thinking"),
                    _ => return,
                };
                let (Some(message_id), Some(index), Some(text)) = (
                    turn.stream_message.clone(),
                    event.get("index").and_then(Value::as_u64),
                    delta.and_then(|d| d.get(field)).and_then(Value::as_str),
                ) else {
                    return;
                };
                self.emit_delta(turn, &message_id, index, kind, text);
            }
            // A thinking block can start with text already (v1 :6799-6808).
            Some("content_block_start") => {
                let block = event.get("content_block");
                if block.and_then(|b| b.get("type")).and_then(Value::as_str) != Some("thinking") {
                    return;
                }
                let (Some(message_id), Some(index), Some(text)) = (
                    turn.stream_message.clone(),
                    event.get("index").and_then(Value::as_u64),
                    block
                        .and_then(|b| b.get("thinking"))
                        .and_then(Value::as_str),
                ) else {
                    return;
                };
                self.emit_delta(
                    turn,
                    &message_id,
                    index,
                    ContentStreamKind::ReasoningText,
                    text,
                );
            }
            _ => {}
        }
    }

    /// A live delta on the block's item id (`<message id>:<block index>`, the id its completed
    /// item gets from the snapshot). Assistant text keeps the `TextDelta` shorthand.
    fn emit_delta(
        &self,
        turn: &Turn,
        message_id: &str,
        index: u64,
        kind: ContentStreamKind,
        text: &str,
    ) {
        if text.is_empty() {
            return;
        }
        let turn_id = turn.id.clone();
        let item_id = ItemId::from(format!("{message_id}:{index}"));
        let text = text.to_string();
        self.emit(match kind {
            ContentStreamKind::AssistantText => EngineEvent::TextDelta {
                turn_id,
                item_id,
                text,
            },
            stream_kind => EngineEvent::ContentDelta {
                turn_id,
                item_id,
                stream_kind,
                text,
            },
        });
    }

    fn on_assistant(&self, state: &mut State, message: &Value) {
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        let body = message.get("message").cloned().unwrap_or(Value::Null);
        // Claude's own error frames ("<synthetic>" model with an `error`) are not model output.
        if let Some(error) = message.get("error").and_then(Value::as_str) {
            if error == "authentication_failed" {
                turn.auth_failure = true;
            }
            if error == "rate_limit" {
                turn.usage_limit = true;
            }
            if body.get("model").and_then(Value::as_str) == Some("<synthetic>") {
                return;
            }
        }
        self.track_snapshot_usage(state, &body);
        let Some(turn_id) = state.turn.as_ref().map(|t| t.id.clone()) else {
            return;
        };
        let message_id = body
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(util::uuid);
        let Some(content) = body.get("content").and_then(Value::as_array) else {
            return;
        };
        for block in content {
            let index = {
                let Some(turn) = state.turn.as_mut() else {
                    return;
                };
                let next = turn.blocks.entry(message_id.clone()).or_insert(0);
                let index = *next;
                *next += 1;
                index
            };
            let id = format!("{message_id}:{index}");
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    let text = block
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if text.trim().is_empty() {
                        continue;
                    }
                    self.flush_text(state, AssistantMessagePhase::Commentary);
                    if let Some(turn) = state.turn.as_mut() {
                        turn.held_text = Some((id, text.to_string()));
                        turn.saw_text = true;
                    }
                }
                Some("thinking") => {
                    let text = block
                        .get("thinking")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if text.trim().is_empty() {
                        continue;
                    }
                    let item = self.item(
                        state,
                        &turn_id,
                        &id,
                        Some(&id),
                        TurnItemStatus::Completed,
                        TurnItemBody::Reasoning {
                            text: text.to_string(),
                            streaming: false,
                        },
                    );
                    self.complete(state, &turn_id, item, Some(&id));
                }
                Some("tool_use") | Some("server_tool_use") | Some("mcp_tool_use") => {
                    let (Some(tool_id), Some(name)) = (
                        block.get("id").and_then(Value::as_str),
                        block.get("name").and_then(Value::as_str),
                    ) else {
                        continue;
                    };
                    self.flush_text(state, AssistantMessagePhase::Commentary);
                    let input = block.get("input").cloned().unwrap_or(json!({}));
                    // v1 projects a root TodoWrite as the todo list (ClaudeAdapterV2.ts:7553).
                    if name == "TodoWrite" {
                        let steps = items::todo_steps(&input);
                        let item = self.item(
                            state,
                            &turn_id,
                            tool_id,
                            Some(tool_id),
                            TurnItemStatus::Completed,
                            TurnItemBody::TodoList {
                                plan_id: PlanId::from(tool_id),
                                steps,
                                explanation: None,
                            },
                        );
                        self.complete(state, &turn_id, item, Some(tool_id));
                    }
                    if items::is_subagent_tool(name) {
                        let input_model = input
                            .get("model")
                            .and_then(Value::as_str)
                            .and_then(|m| sanitize_subagent_name(m, 200));
                        let prompt = input
                            .get("prompt")
                            .or_else(|| input.get("description"))
                            .and_then(Value::as_str);
                        Self::ensure_subagent_trace(state, tool_id, input_model, prompt);
                    }
                    if let Some(turn) = state.turn.as_mut() {
                        let started = turn.tools.get(tool_id).and_then(|c| c.started.clone());
                        turn.tools.insert(
                            tool_id.to_string(),
                            ToolCall {
                                name: name.to_string(),
                                input,
                                started,
                            },
                        );
                    }
                    self.start_tool(state, &turn_id, tool_id);
                }
                Some(other) if other.ends_with("_tool_result") => {
                    if let Some(tool_id) = block.get("tool_use_id").and_then(Value::as_str) {
                        let is_error = block
                            .get("content")
                            .and_then(|c| c.get("type"))
                            .and_then(Value::as_str)
                            .is_some_and(|t| t.ends_with("_error"));
                        self.complete_tool(state, tool_id, block.get("content"), None, is_error);
                    }
                }
                _ => {}
            }
        }
    }

    /// v1 assistant-snapshot usage (`ClaudeAdapterV2.ts:7176-7201`): a root snapshot of a message
    /// the stream did not start is measured; one the stream started only fills in input the
    /// stream lacked. CLI-generated `<synthetic>` frames report zero usage, not context usage.
    fn track_snapshot_usage(&self, state: &mut State, body: &Value) {
        if body.get("model").and_then(Value::as_str) == Some("<synthetic>") {
            return;
        }
        let Some(snapshot) = body.get("usage").filter(|u| !u.is_null()) else {
            return;
        };
        let message_id = body
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        let sample = match turn.stream_usage.as_mut() {
            Some((id, _)) if *id != message_id => None,
            None => None,
            Some((_, None)) => return,
            Some((_, Some(stream))) => {
                if usage::message_input_tokens(stream) > 0
                    || usage::message_input_tokens(snapshot) == 0
                {
                    return;
                }
                let output = usage::token_count(snapshot.get("output_tokens"))
                    .unwrap_or(0)
                    .max(usage::token_count(stream.get("output_tokens")).unwrap_or(0));
                let mut combined = snapshot.clone();
                if let Some(map) = combined.as_object_mut() {
                    map.insert("output_tokens".into(), json!(output));
                }
                *stream = combined.clone();
                Some(combined)
            }
        };
        let sample = match sample {
            Some(sample) => sample,
            None => {
                turn.last_usage = None;
                turn.stream_usage = Some((message_id, Some(snapshot.clone())));
                snapshot.clone()
            }
        };
        self.emit_usage(state, UsageSample::Message(sample), None);
    }

    /// The model's context window: the bundled catalog, else what Claude reported for it.
    fn context_window(state: &State) -> Option<u64> {
        let model = &state.model.api_model_id;
        usage::catalog_context_window(model).or_else(|| state.reported_windows.get(model).copied())
    }

    /// Emit the turn's context usage (v1 emitContextUsage); usage without input is skipped and
    /// is not remembered.
    fn emit_usage(
        &self,
        state: &mut State,
        sample: UsageSample,
        cost: Option<goat2_contracts::TokenUsageCost>,
    ) {
        let max_tokens = Self::context_window(state);
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        let Some(mut snapshot) = usage::snapshot(&sample, max_tokens, turn.auto_compact_window)
        else {
            return;
        };
        snapshot.cost = cost;
        turn.last_usage = Some(sample);
        self.emit(EngineEvent::TokenUsage {
            turn_id: Some(turn.id.clone()),
            usage: snapshot,
        });
    }

    fn on_user(&self, state: &mut State, message: &Value) {
        if state.turn.is_none() || message.get("isReplay").and_then(Value::as_bool) == Some(true) {
            return;
        }
        let Some(content) = message
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
        else {
            return;
        };
        let results: Vec<&Value> = content
            .iter()
            .filter(|part| part.get("tool_use_id").and_then(Value::as_str).is_some())
            .collect();
        let structured = if results.len() == 1 {
            message.get("tool_use_result")
        } else {
            None
        };
        for result in results {
            let tool_id = result
                .get("tool_use_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let is_error = result.get("is_error").and_then(Value::as_bool) == Some(true);
            self.complete_tool(state, tool_id, result.get("content"), structured, is_error);
        }
    }

    fn complete_tool(
        &self,
        state: &mut State,
        tool_id: &str,
        content: Option<&Value>,
        structured: Option<&Value>,
        is_error: bool,
    ) {
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        let Some(call) = turn.tools.remove(tool_id) else {
            return;
        };
        let turn_id = turn.id.clone();
        // Projected when they were requested or used.
        if matches!(
            call.name.as_str(),
            "AskUserQuestion" | "ExitPlanMode" | "TodoWrite"
        ) {
            return;
        }
        let status = if is_error {
            TurnItemStatus::Failed
        } else {
            TurnItemStatus::Completed
        };
        if items::is_subagent_tool(&call.name) {
            let text = content.map(items::tool_result_text).unwrap_or_default();
            if !is_error && items::is_async_launch_ack(structured, &text) {
                state.async_subagents.insert(
                    tool_id.to_string(),
                    BackgroundSubagent {
                        call,
                        turn_id: turn_id.clone(),
                    },
                );
                return;
            }
            let body = self.subagent_body(
                state,
                tool_id,
                &call,
                Some(items::subagent_result_text(&text)),
            );
            self.emit(EngineEvent::SubagentUpdate {
                turn_id: Some(turn_id.clone()),
                subagent_id: tool_id.to_string(),
                status: status.clone(),
                title: None,
                progress: None,
            });
            let item = self.item(state, &turn_id, tool_id, Some(tool_id), status, body);
            self.complete(state, &turn_id, item, Some(tool_id));
            return;
        }
        let mut body = items::tool_body(&call.name, &call.input, structured, is_error);
        // The tool's final output stays on the item (owner 2026-12-01, docs/lanes/PART1.md data
        // rules): the store keeps it, redacted and capped, as the item's blob. Only this driver
        // knows the GOAT bearer and the instance's secrets, so they are scrubbed here.
        match &mut body {
            TurnItemBody::CommandExecution { output, .. } => {
                *output = items::command_output_text(content, structured)
                    .map(|text| self.tool_redaction.scrub_output_text(&text));
            }
            TurnItemBody::DynamicTool {
                tool_name,
                input,
                output,
                output_meta,
                tool_summary,
                ..
            } => {
                let stored = items::stored_output(content, structured);
                *output_meta = self.output_meta(stored);
                *output = stored.cloned().map(|value| self.redact_value(value));
                if goat2_contracts::is_code_run_tool_call(tool_name.as_deref(), input)
                    && let Some(meta) = output_meta.as_deref()
                    && let Some(calls) = meta.inner_calls.as_deref()
                {
                    let total = meta
                        .inner_calls_total
                        .as_ref()
                        .and_then(|n| n.as_u64())
                        .and_then(|n| u32::try_from(n).ok());
                    let safe_title = self
                        .tool_redaction
                        .scrub_safe_cell_title(input.get("title").and_then(Value::as_str));
                    *tool_summary = goat2_contracts::format_code_run_summary(
                        calls,
                        total,
                        safe_title.as_deref(),
                    )
                    .map(|s| self.tool_redaction.scrub_text(&s));
                }
            }
            _ => {}
        }
        self.scrub_goat_target(&mut body);
        self.scrub_file_change_patch(&mut body);
        let mut item = self.item(state, &turn_id, tool_id, Some(tool_id), status, body);
        item.title = Some(call.name.clone());
        if let Some((ordinal, started_at)) = call.started {
            item.ordinal = ordinal;
            item.started_at = Some(started_at);
        }
        self.complete(state, &turn_id, item, Some(tool_id));
    }

    /// The compact metadata of a finished tool's output (v1 WireProjection: compactDynamicToolOutput
    /// of the stored output of every `dynamic_tool` item), so html-render and McpApp rows survive.
    /// Metadata that the session or shared credential rules would change is dropped whole.
    fn output_meta(
        &self,
        value: Option<&Value>,
    ) -> Option<Box<goat2_contracts::CompactToolOutput>> {
        let compact = goat2_contracts::tool_output::compact_dynamic_tool_output(value)?;
        self.tool_redaction
            .scrub_output_meta_drop_if_changed(compact)
    }

    /// A goat_call target the session or shared credential rules would change is scrubbed (the
    /// Codex driver's `scrub_tool_call` rule), on the running row and the finished one alike:
    /// a changed `"path"` drops the whole target, and any other changed key is removed alone.
    fn scrub_goat_target(&self, body: &mut TurnItemBody) {
        if let TurnItemBody::DynamicTool {
            tool_name: Some(name),
            input,
            ..
        } = body
            && (name == items::GOAT_CALL_TOOL
                || goat2_contracts::is_code_run_tool_call(Some(name), input))
        {
            self.tool_redaction.scrub_target(input);
        }
    }

    /// Scrub session-scoped secrets (MCP bearer token and instance external-MCP needles) out of a
    /// `FileChange` inline patch and re-check the 64 KiB cap, on running, completed, and turn-end
    /// closed rows alike.
    fn scrub_file_change_patch(&self, body: &mut TurnItemBody) {
        items::scrub_file_change_patch(body, |text| self.tool_redaction.scrub_output_text(text));
    }

    /// Whether a tool call shows as a running item while it runs (v1 ensureToolCallStarted from
    /// the root assistant frame, ClaudeAdapterV2.ts:7531-7573). Not the subagent launch (a
    /// subagent row), and not the calls projected as something else: the question and plan
    /// cards and the todo list, which no tool item ever completes.
    fn shows_running(name: &str) -> bool {
        !items::is_subagent_tool(name)
            && !matches!(name, "AskUserQuestion" | "ExitPlanMode" | "TodoWrite")
    }

    /// Send the call as a running item (`ItemStarted`, status running, no output) once; its
    /// `ItemCompleted` (same id) keeps the ordinal taken here (v1 startToolCall,
    /// ClaudeAdapterV2.ts:4745-4790).
    fn start_tool(&self, state: &mut State, turn_id: &str, tool_id: &str) {
        let Some(call) = state
            .turn
            .as_ref()
            .and_then(|t| t.tools.get(tool_id))
            .cloned()
        else {
            return;
        };
        if call.started.is_some() || !Self::shows_running(&call.name) {
            return;
        }
        let mut body = items::tool_body(&call.name, &call.input, None, false);
        self.scrub_goat_target(&mut body);
        self.scrub_file_change_patch(&mut body);
        let mut item = self.item(
            state,
            turn_id,
            tool_id,
            Some(tool_id),
            TurnItemStatus::Running,
            body,
        );
        item.title = Some(call.name.clone());
        item.started_at = Some(item.updated_at.clone());
        item.completed_at = None;
        if let Some(entry) = state.turn.as_mut().and_then(|t| t.tools.get_mut(tool_id)) {
            entry.started = Some((item.ordinal, item.updated_at.clone()));
        }
        self.emit(EngineEvent::ItemStarted {
            turn_id: turn_id.to_string(),
            item: Box::new(item),
        });
    }

    /// End every call of this turn still shown running (v1 endToolCalls at turn end,
    /// ClaudeAdapterV2.ts:5362-5368: failed for a completed turn, else the turn's status), so no
    /// running row outlives its turn.
    fn end_open_tools(&self, state: &mut State, turn: &mut Turn, status: TurnItemStatus) {
        let mut open: Vec<(String, ToolCall)> = turn
            .tools
            .iter()
            .filter(|(_, call)| call.started.is_some())
            .map(|(id, call)| (id.clone(), call.clone()))
            .collect();
        open.sort_by_key(|(_, call)| call.started.as_ref().map(|(ordinal, _)| *ordinal));
        for (tool_id, call) in open {
            turn.tools.remove(&tool_id);
            let failed = matches!(status, TurnItemStatus::Failed);
            let mut body = items::tool_body(&call.name, &call.input, None, failed);
            self.scrub_goat_target(&mut body);
            self.scrub_file_change_patch(&mut body);
            let mut item = self.item(
                state,
                &turn.id,
                &tool_id,
                Some(&tool_id),
                status.clone(),
                body,
            );
            item.title = Some(call.name.clone());
            if let Some((ordinal, started_at)) = call.started {
                item.ordinal = ordinal;
                item.started_at = Some(started_at);
            }
            let turn_id = turn.id.clone();
            self.complete(state, &turn_id, item, Some(&tool_id));
        }
    }

    fn on_result(&self, state: &mut State, message: &Value) {
        if state.turn.is_none() {
            return;
        }
        // v1 reportedContext.record: a newly reported window re-measures the last usage. GOAT 2
        // also carries Claude's total_cost_usd on that measurement, before the turn settles.
        let changed =
            usage::record_reported_windows(&mut state.reported_windows, message.get("modelUsage"));
        let cost = usage::result_cost(message);
        if (changed || cost.is_some())
            && let Some(last) = state.turn.as_ref().and_then(|t| t.last_usage.clone())
        {
            self.emit_usage(state, last, cost);
        }
        // A uuid echo is Claude's acceptance and read of that steer (v1 markSteersAccepted): it
        // goes through the same path as a lifecycle verdict, settling a waiting `steer` call.
        let echoed = protocol::echoed_prompt_uuids(message);
        for uuid in &echoed {
            self.mark_steer(state, uuid, SteerPhase::Consumed);
        }
        let Some(turn) = state.turn.as_mut() else {
            return;
        };
        let completed = !turn.interrupted
            && message.get("subtype").and_then(Value::as_str) == Some("success")
            && message.get("is_error").and_then(Value::as_bool) != Some(true);
        // v1 isClaudeActiveSteeringAbortResult (ClaudeAdapterV2.ts:7830): in a steered turn, a
        // segment cut by the steer (aborted_streaming/aborted_tools) does not end the turn.
        let steer_abort = !turn.interrupted
            && turn.steered
            && matches!(
                message.get("terminal_reason").and_then(Value::as_str),
                Some("aborted_streaming" | "aborted_tools")
            );
        // v1 holdSuccessfulResult: a success that echoes prompt uuids while a steer is still
        // pending is held; the steer runs as the continuation of this turn.
        let hold = completed && !echoed.is_empty() && Self::steers_outstanding(turn);
        if steer_abort || hold {
            turn.held_result = Some(message.clone());
            turn.absorbed_result = true;
            self.flush_text(state, AssistantMessagePhase::Commentary);
            return;
        }
        self.finish(state, message);
    }

    /// Settle the active turn from a result frame.
    fn finish(&self, state: &mut State, message: &Value) {
        let Some(turn) = state.turn.as_ref() else {
            return;
        };
        let turn_id = turn.id.clone();
        let interrupted = turn.interrupted;
        let auth_failure = turn.auth_failure
            || (message.get("is_error").and_then(Value::as_bool) == Some(true)
                && message
                    .get("result")
                    .and_then(Value::as_str)
                    .is_some_and(|text| text.starts_with("Failed to authenticate")));
        let usage_limit = turn.usage_limit;
        let saw_text = turn.saw_text;
        let mut outcome = result_outcome(message, interrupted, usage_limit);
        if auth_failure && !matches!(outcome, TurnOutcome::Interrupted) {
            let text = signed_out_message(
                &self.cwd,
                // A home the instance gave is not named (it would land in the stored failure).
                if self.home_from_instance {
                    None
                } else {
                    self.launch
                        .env
                        .iter()
                        .rev()
                        .find(|(k, _)| k == "CLAUDE_CONFIG_DIR")
                        .map(|(_, v)| v.as_str())
                },
            );
            // Claude's sign-in is not answered through the engine (the person runs
            // `claude auth login`), so the request has no engine key.
            self.emit(EngineEvent::AuthRequired {
                key: None,
                turn_id: Some(turn_id.clone()),
                url: None,
                message: text.clone(),
            });
            outcome = TurnOutcome::Failed { reason: text };
        }
        if matches!(outcome, TurnOutcome::Done) {
            if state.turn.as_ref().is_some_and(|t| t.held_text.is_some()) {
                self.flush_text(state, AssistantMessagePhase::FinalAnswer);
            } else if !saw_text
                && let Some(text) = message
                    .get("result")
                    .and_then(Value::as_str)
                    .filter(|t| !t.trim().is_empty())
            {
                // v1 fallbackText: the result carries the answer when no text frame did.
                if let Some(turn) = state.turn.as_mut() {
                    turn.held_text = Some((format!("{turn_id}:result"), text.to_string()));
                }
                self.flush_text(state, AssistantMessagePhase::FinalAnswer);
            }
        } else {
            self.flush_text(state, AssistantMessagePhase::Commentary);
        }
        for (key, _) in state.pending.drain() {
            self.emit(EngineEvent::RequestClosed { key });
        }
        if let Some(mut turn) = state.turn.take() {
            let tools_status = match &outcome {
                TurnOutcome::Interrupted => TurnItemStatus::Interrupted,
                TurnOutcome::Done | TurnOutcome::Failed { .. } => TurnItemStatus::Failed,
            };
            self.end_open_tools(state, &mut turn, tools_status);
            state.turn = Some(turn);
        }
        let steers = state
            .turn
            .as_mut()
            .map(|turn| std::mem::take(&mut turn.steers))
            .unwrap_or_default();
        let ended = match &outcome {
            TurnOutcome::Done => "Claude finished the turn".to_string(),
            TurnOutcome::Interrupted => "the turn was interrupted".to_string(),
            TurnOutcome::Failed { reason } => reason.clone(),
        };
        // A steer with no evidence of being read is Cancelled (the contract's "left unread"); v1
        // finalize would call it completed with a completed turn, which would lose it.
        self.end_steers(&turn_id, steers, &mut state.steer_waiters, &ended);
        state.turn = None;
        state.last_finished = Some(turn_id.clone());
        self.emit(EngineEvent::TurnFinished { turn_id, outcome });
        self.settled.notify_waiters();
        // A steer still waiting to learn whether this CLI reports lifecycle frames stops waiting.
        self.lifecycle_known.notify_waiters();
    }

    fn on_control_request(&self, request_id: &str, request: &Value) {
        let subtype = request.get("subtype").and_then(Value::as_str).unwrap_or("");
        match subtype {
            "can_use_tool" => self.on_can_use_tool(request_id, request),
            // GOAT declares no SDK hooks, SDK MCP servers or dialog kinds (R21-R23, R41).
            "hook_callback" => {
                let id = protocol::str_field(request, "callback_id").unwrap_or_default();
                self.write(&protocol::control_error(
                    request_id,
                    &format!("No hook callback found for ID: {id}"),
                ));
            }
            "mcp_message" => {
                let name = protocol::str_field(request, "server_name").unwrap_or_default();
                self.write(&protocol::control_error(
                    request_id,
                    &format!("SDK MCP server not found: {name}"),
                ));
            }
            // Bridge MCP elicitations into the standard interactive request flow (matching ACP).
            "elicitation" => self.on_elicitation(request_id, request),
            other => {
                self.write(&protocol::control_error(
                    request_id,
                    &format!("Unsupported control request subtype: {other}"),
                ));
            }
        }
    }

    fn on_elicitation(&self, request_id: &str, request: &Value) {
        let mode = protocol::str_field(request, "mode").unwrap_or_else(|| "form".to_owned());
        let server_name = protocol::str_field(request, "mcp_server_name")
            .or_else(|| protocol::str_field(request, "server_name"))
            .or_else(|| protocol::str_field(request, "serverName"))
            .unwrap_or_else(|| "MCP server".to_owned());
        let message = protocol::str_field(request, "message")
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| format!("{server_name} requested confirmation."));
        let url = protocol::str_field(request, "url").filter(|u| !u.trim().is_empty());
        let schema = request
            .get("requested_schema")
            .or_else(|| request.get("requestedSchema"))
            .cloned()
            .unwrap_or_else(|| json!({}));

        let Ok(mut guard) = self.state.lock() else {
            return;
        };
        let state = &mut *guard;
        let Some(now_turn) = state.turn.as_ref().map(|t| t.id.clone()) else {
            drop(guard);
            self.write(&protocol::control_success(
                request_id,
                json!({"action": "cancel"}),
            ));
            return;
        };
        self.report_turn_started(state);
        let native_id = format!("mcp-elicitation:{request_id}");

        let form_questions = if mode == "form" {
            elicitation_form_questions(&schema, &message)
        } else {
            Vec::new()
        };
        if !form_questions.is_empty() {
            let summary = items::truncate(&message, 200);
            let item = self.item(
                state,
                &now_turn,
                &native_id,
                Some(&native_id),
                TurnItemStatus::Waiting,
                TurnItemBody::UserInputRequest {
                    restart_message_eligible: Some(false),
                    request_id: RequestId::from(request_id),
                    questions: form_questions,
                },
            );
            state
                .pending
                .insert(request_id.to_owned(), Pending::ElicitationForm { schema });
            self.emit(EngineEvent::RequestOpened {
                turn_id: now_turn,
                key: request_id.to_owned(),
                item_id: Some(ItemId::from(native_id.as_str())),
                kind: RequestKind::Question,
                summary,
                item: Some(Box::new(item)),
            });
            return;
        }

        let prompt = match url {
            Some(ref u) if mode == "url" => format!("{message}\n{u}"),
            _ => message.clone(),
        };
        let options = vec![
            goat2_contracts::ApprovalOption {
                decision: goat2_contracts::ApprovalDecision::Cancel,
                label: "Cancel".into(),
                warning: None,
            },
            goat2_contracts::ApprovalOption {
                decision: goat2_contracts::ApprovalDecision::Decline,
                label: "Decline".into(),
                warning: None,
            },
            goat2_contracts::ApprovalOption {
                decision: goat2_contracts::ApprovalDecision::Accept,
                label: "Approve".into(),
                warning: None,
            },
        ];
        let item = self.item(
            state,
            &now_turn,
            &native_id,
            Some(&native_id),
            TurnItemStatus::Waiting,
            TurnItemBody::ApprovalRequest {
                request_id: RequestId::from(request_id),
                request_kind: goat2_contracts::ProviderRequestKind::McpElicitation,
                prompt: Some(prompt.clone()),
                reason: Some(server_name),
                options: Some(options),
            },
        );
        state
            .pending
            .insert(request_id.to_owned(), Pending::Elicitation { mode, schema });
        self.emit(EngineEvent::RequestOpened {
            turn_id: now_turn,
            key: request_id.to_owned(),
            item_id: Some(ItemId::from(native_id.as_str())),
            kind: RequestKind::Approval,
            summary: items::truncate(&prompt, 200),
            item: Some(Box::new(item)),
        });
    }

    fn deny(&self, request_id: &str, tool_use_id: &str, message: &str, interrupt: bool) {
        let mut response = json!({
            "behavior": "deny",
            "message": message,
            "toolUseID": tool_use_id,
        });
        if interrupt {
            response["interrupt"] = json!(true);
        }
        self.write(&protocol::control_success(request_id, response));
    }

    fn allow(&self, request_id: &str, tool_use_id: &str, input: Value) {
        self.write(&protocol::control_success(
            request_id,
            json!({"behavior": "allow", "updatedInput": input, "toolUseID": tool_use_id}),
        ));
    }

    fn on_can_use_tool(&self, request_id: &str, request: &Value) {
        let tool_name = protocol::str_field(request, "tool_name").unwrap_or_default();
        let tool_use_id = protocol::str_field(request, "tool_use_id").unwrap_or_default();
        let input = request.get("input").cloned().unwrap_or(json!({}));
        let Ok(mut guard) = self.state.lock() else {
            return;
        };
        let state = &mut *guard;
        let Some(turn_id) = state.turn.as_ref().map(|t| t.id.clone()) else {
            drop(guard);
            self.deny(
                request_id,
                &tool_use_id,
                "Claude V2 adapter has no active turn for this tool request.",
                false,
            );
            return;
        };
        // The request belongs to the active turn (also one the driver answers itself below), so
        // the turn is announced first even if no frame of it was handled yet.
        self.report_turn_started(state);
        let goat_run_auto_allowed = matches!(
            state.permission_mode,
            PermissionMode::BypassPermissions | PermissionMode::AcceptEdits | PermissionMode::Auto
        );
        if tool_name.starts_with(items::GOAT_MCP_TOOL_PREFIX)
            && (state.permission_mode == PermissionMode::BypassPermissions
                || items::is_read_only_goat_mcp_call(&tool_name, &input)
                || (goat_run_auto_allowed && items::is_goat_run_mcp_call(&tool_name, &input)))
        {
            drop(guard);
            self.allow(request_id, &tool_use_id, input);
            return;
        }
        // GOAT 1's computer-use MCP server is `cua-driver` (provider-core mcpSession.ts:86), so its
        // tools are `mcp__cua-driver__*` (ClaudeAdapterV2.ts:747); no driver is attached to a GOAT 2
        // Claude session, so v1 denies (ClaudeAdapterV2.ts:8261-8272).
        if tool_name.starts_with(CUA_MCP_TOOL_PREFIX) {
            drop(guard);
            self.deny(
                request_id,
                &tool_use_id,
                "Computer use is not attached to this thread.",
                false,
            );
            return;
        }
        if let Some(turn) = state.turn.as_mut() {
            turn.tools
                .entry(tool_use_id.clone())
                .or_insert_with(|| ToolCall {
                    name: tool_name.clone(),
                    input: input.clone(),
                    started: None,
                });
        }
        let now_turn = turn_id.clone();
        match tool_name.as_str() {
            "AskUserQuestion" => {
                let questions = items::user_input_questions(&input);
                let summary = questions
                    .first()
                    .map(|q| q.question.clone())
                    .unwrap_or_else(|| "Claude has a question".into());
                let item = self.item(
                    state,
                    &now_turn,
                    &tool_use_id,
                    Some(&tool_use_id),
                    TurnItemStatus::Waiting,
                    TurnItemBody::UserInputRequest {
                        restart_message_eligible: (!questions.is_empty()
                            && questions.iter().all(|q| !q.question.trim().is_empty()))
                        .then_some(true),
                        request_id: RequestId::from(tool_use_id.as_str()),
                        questions,
                    },
                );
                state.pending.insert(
                    request_id.to_string(),
                    Pending::Question {
                        tool_use_id: tool_use_id.clone(),
                        input,
                    },
                );
                self.emit(EngineEvent::RequestOpened {
                    turn_id: now_turn,
                    key: request_id.to_string(),
                    item_id: Some(ItemId::from(tool_use_id.as_str())),
                    kind: RequestKind::Question,
                    summary: items::truncate(&summary, 200),
                    item: Some(Box::new(item)),
                });
            }
            "ExitPlanMode" => {
                if let Some(markdown) = items::proposed_plan(&input) {
                    let item = self.item(
                        state,
                        &now_turn,
                        &tool_use_id,
                        Some(&tool_use_id),
                        TurnItemStatus::Completed,
                        TurnItemBody::ProposedPlan {
                            plan_id: PlanId::from(tool_use_id.as_str()),
                            markdown,
                            streaming: false,
                        },
                    );
                    self.complete(state, &now_turn, item, Some(&tool_use_id));
                }
                drop(guard);
                self.deny(
                    request_id,
                    &tool_use_id,
                    "The client captured your proposed plan. Stop here and wait for the user's feedback or implementation request in a later turn.",
                    false,
                );
            }
            _ => {
                let decision_reason = protocol::str_field(request, "decision_reason");
                if let Some(message) = items::removal_denial(
                    &tool_name,
                    state.permission_mode == PermissionMode::BypassPermissions,
                    request.get("matched_ask_rule").is_some(),
                    decision_reason.as_deref(),
                ) {
                    drop(guard);
                    self.deny(request_id, &tool_use_id, &message, false);
                    return;
                }
                let request_kind = items::classify_tool(&tool_name).1;
                let command = input
                    .get("command")
                    .and_then(Value::as_str)
                    .filter(|c| !c.trim().is_empty())
                    .map(str::to_owned);
                let prompt = if goat2_contracts::is_screen_tool_call(Some(&tool_name), &input) {
                    "Screen tool".to_string()
                } else if goat2_contracts::is_code_run_tool_call(Some(&tool_name), &input) {
                    "Code mode".to_string()
                } else if items::is_goat_run_mcp_call(&tool_name, &input) {
                    protocol::str_field(request, "title")
                        .or_else(|| protocol::str_field(request, "description"))
                        .or_else(|| decision_reason.clone())
                        .unwrap_or_else(|| {
                            if tool_name == items::GOAT_CALL_TOOL {
                                items::summarize_tool_request(&tool_name, &input)
                            } else {
                                tool_name.clone()
                            }
                        })
                } else if tool_name == items::GOAT_CALL_TOOL {
                    protocol::str_field(request, "title")
                        .or_else(|| protocol::str_field(request, "description"))
                        .or_else(|| decision_reason.clone())
                        .unwrap_or_else(|| items::summarize_tool_request(&tool_name, &input))
                } else {
                    command
                        .or_else(|| protocol::str_field(request, "title"))
                        .or_else(|| protocol::str_field(request, "description"))
                        .or_else(|| decision_reason.clone())
                        .unwrap_or_else(|| items::summarize_tool_request(&tool_name, &input))
                };
                // Never offer session-wide "Accept for session" on `mcp__goat__goat_call` or
                // any `goat_run` spelling: one session rule for a GOAT dispatcher would
                // permanently bypass `can_use_tool` for all destructive/write GOAT MCP paths in
                // the session.
                let suppress_always_allow = tool_name == items::GOAT_CALL_TOOL
                    || items::is_goat_run_mcp_call(&tool_name, &input)
                    || request
                        .get("suppress_always_allow_rule")
                        .and_then(Value::as_bool)
                        == Some(true);
                let (reason, options) = items::approval_presentation(
                    &prompt,
                    decision_reason.as_deref(),
                    suppress_always_allow,
                );
                let item = self.item(
                    state,
                    &now_turn,
                    &tool_use_id,
                    Some(&tool_use_id),
                    TurnItemStatus::Waiting,
                    TurnItemBody::ApprovalRequest {
                        request_id: RequestId::from(tool_use_id.as_str()),
                        request_kind,
                        prompt: Some(prompt.clone()),
                        reason,
                        options,
                    },
                );
                state.pending.insert(
                    request_id.to_string(),
                    Pending::Approval {
                        tool_name,
                        tool_use_id: tool_use_id.clone(),
                        input,
                        suggestions: request.get("permission_suggestions").cloned(),
                    },
                );
                self.emit(EngineEvent::RequestOpened {
                    turn_id: now_turn,
                    key: request_id.to_string(),
                    item_id: Some(ItemId::from(tool_use_id.as_str())),
                    kind: RequestKind::Approval,
                    summary: items::truncate(&prompt, 200),
                    item: Some(Box::new(item)),
                });
            }
        }
    }

    /// The user frame content for these inputs: text with attachment paths, then images
    /// (v1 `providerMessageTextWithAttachmentPaths` and the Claude image blocks,
    /// `ClaudeAdapterV2.attachments`).
    async fn content(&self, inputs: &[EngineInput]) -> Result<Value, String> {
        let snapshot = inputs.iter().find_map(|input| input.native_skills.clone());
        let skills = snapshot.as_ref().map(|s| s.0.as_slice()).unwrap_or(&[]);
        let dispatch = if snapshot.is_some() {
            crate::skill_dispatch::dispatch(inputs, skills)?
        } else {
            None
        };
        let mut text = inputs
            .iter()
            .map(|input| input.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        // Claude runs `/goal` only when it opens the prompt, so a goal stays one block with
        // its mentions inline and no trailing skill command (v1 ClaudeUserMessage.ts:21-35).
        let dispatch = match dispatch {
            Some((leading, _)) if goat2_engine_api::codex_goal_command(&text).is_some() => {
                Some((Some(leading.unwrap_or_else(|| text.clone())), None))
            }
            Some((leading, command)) => Some((leading, Some(command))),
            None => None,
        };
        let prompt_effort = self.state.lock().ok().and_then(|s| s.prompt_effort.clone());
        if prompt_effort.is_some() {
            text = crate::catalog::apply_prompt_effort(&text, prompt_effort.as_deref());
        }
        let attachments: Vec<&ChatAttachment> =
            inputs.iter().flat_map(|i| i.attachments.iter()).collect();
        if attachments.is_empty() && dispatch.is_none() {
            return Ok(json!(text));
        }
        let resolve = |a: &ChatAttachment| {
            self.options
                .attachments
                .as_ref()
                .and_then(|resolver| resolver(&self.thread_id, a))
        };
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
        let mut blocks = if let Some((leading, _)) = &dispatch {
            let mut leading = leading.clone().unwrap_or_default();
            if prompt_effort.as_deref() == Some("ultrathink") {
                leading = crate::catalog::apply_prompt_effort(&leading, prompt_effort.as_deref());
            }
            for attachment in &attachments {
                let kind = if attachment.kind == ChatAttachmentType::Image {
                    "image"
                } else {
                    "file"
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
                if !leading.is_empty() {
                    leading.push_str("\n\n");
                }
                leading.push_str(&context);
            }
            if leading.is_empty() {
                vec![]
            } else {
                vec![json!({"type": "text", "text": leading})]
            }
        } else {
            vec![json!({"type": "text", "text": text})]
        };
        for attachment in attachments {
            if attachment.kind != ChatAttachmentType::Image
                || !["image/gif", "image/jpeg", "image/png", "image/webp"]
                    .contains(&attachment.mime_type.as_str())
            {
                continue;
            }
            let Some(path) = resolve(attachment) else {
                return Err(format!(
                    "Image attachment '{}' could not be found.",
                    attachment.name
                ));
            };
            let bytes = util::read_no_follow(&path).map_err(|error| {
                format!(
                    "Image attachment '{}' could not be read: {error}",
                    attachment.name
                )
            })?;
            blocks.push(json!({"type": "image", "source": {
                "type": "base64",
                "media_type": attachment.mime_type,
                "data": util::base64(&bytes),
            }}));
        }
        if let Some((_, Some(command))) = dispatch {
            blocks.push(json!({"type":"text", "text":command}));
        }
        Ok(Value::Array(blocks))
    }

    async fn apply_settings(self: &Arc<Self>, settings: &TurnSettings) -> Result<(), String> {
        let mut model = CompiledModel::compile(&settings.model_selection);
        apply_instance_model_route(&self.model_routes, &self.provider_instance_id, &mut model);
        let (current_model, current_mode, pinned, session_id) = {
            let state = self.state.lock().map_err(|_| "state poisoned")?;
            (
                state.model.clone(),
                state.permission_mode,
                state.pinned_mode,
                state.session_id.clone(),
            )
        };
        let mode = if matches!(
            settings.runtime_mode,
            goat2_contracts::RuntimeMode::Unknown(_)
        ) {
            PermissionMode::Default
        } else {
            pinned.unwrap_or(PermissionMode::for_runtime_mode(
                settings.runtime_mode.clone(),
            ))
        };
        let relaunch = mode != current_mode
            || model.effort != current_model.effort
            || model.settings != current_model.settings;
        if relaunch {
            // P0-01.8: a reopen writes the session's instructions again (`initialize`). When
            // their memory was withdrawn the reopen is refused here, before the old CLI is
            // touched: no new CLI starts, the turn that needed it is Declined(SEND_REFUSED) and the
            // host restarts the session without memory. This is a check only (its permit is
            // dropped at once); the spawn and the initialize take their own (see [Self::spawn]).
            // Reopens happen only inside a turn start, so a turn always waits for this answer.
            let withdrawn = match &self.session_gate {
                Some(gate) => gate.acquire().await.is_err(),
                None => false,
            };
            if withdrawn {
                return Err(SEND_REFUSED_MEMORY_WITHDRAWN.to_string());
            }
            // v1 refuses to replace a process that runs background work
            // (ClaudeAdapterV2.ts:8918-8926; text from ClaudeQueryRunnerErrors.ts:61-67).
            // v1 reopens the query when its policy or model identity changes. The background check
            // and the generation change are one step under the frame gate, so a task_started frame
            // is either seen (and refuses the reopen) or belongs to the replaced process.
            if self.bump_generation_unless_background().is_none() {
                return Err(BACKGROUND_WORK_BLOCKS_REOPEN.to_string());
            }
            self.kill_process().await;
            let identity = SessionIdentity::Resume(session_id);
            if let Err(error) = self.spawn(&identity, &model, mode).await {
                // Also when the gate refused after the check above (the spawn's own check, or the
                // initialize): the old CLI is gone and the new one got no instructions, so the
                // session ends; the reason stays SEND_REFUSED so the turn is Declined with it.
                self.kill_process().await;
                self.mark_exited(&error);
                return Err(error);
            }
            return Ok(());
        }
        if model.api_model_id != current_model.api_model_id && !model.api_model_id.is_empty() {
            if let Err(error) = self
                .control(
                    json!({"subtype": "set_model", "model": model.api_model_id}),
                    self.options.control_timeout,
                )
                .await
            {
                self.abandon_if_unconfirmed(&error).await;
                return Err(error);
            }
            if let Ok(mut state) = self.state.lock() {
                state.model = model;
            }
        }
        Ok(())
    }

    /// Settle the session after its process is gone for a reason Claude did not report.
    fn mark_exited(&self, reason: &str) {
        if let Some(reason) = self.settle_exit(None, reason) {
            self.emit(EngineEvent::Exited { reason });
        }
    }

    fn turn_active(&self, turn_id: &str) -> bool {
        self.state
            .lock()
            .map(|state| state.turn.as_ref().is_some_and(|t| t.id == turn_id))
            .unwrap_or(false)
    }
}

/// v1 `terminalStatusFromResult` + `providerFailureFromResult` message choice.
fn result_outcome(message: &Value, interrupted: bool, usage_limit: bool) -> TurnOutcome {
    let terminal = message.get("terminal_reason").and_then(Value::as_str);
    if interrupted || matches!(terminal, Some("aborted_tools" | "aborted_streaming")) {
        return TurnOutcome::Interrupted;
    }
    let subtype = message.get("subtype").and_then(Value::as_str).unwrap_or("");
    let is_error = message.get("is_error").and_then(Value::as_bool) == Some(true);
    let status = message.get("api_error_status").and_then(Value::as_u64);
    let errors: Vec<String> = message
        .get("errors")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let listed = errors
        .iter()
        .find(|error| !error.starts_with("[ede_diagnostic]"))
        .cloned();
    if subtype != "success" {
        let joined = errors.join("\n").to_lowercase();
        if joined.contains("interrupt") || joined.contains("cancel") {
            return TurnOutcome::Interrupted;
        }
        return TurnOutcome::Failed {
            reason: listed
                .or_else(|| terminal_error(terminal))
                .unwrap_or_else(|| errors.join("\n"))
                .if_empty(subtype),
        };
    }
    let structured = if status == Some(529) {
        Some("Claude API is overloaded (529). Try again shortly.".to_string())
    } else if status == Some(429) || usage_limit && is_error {
        Some("Claude API rate limit reached. Try again later.".to_string())
    } else {
        terminal_error(terminal)
    };
    if !is_error && structured.is_none() {
        return TurnOutcome::Done;
    }
    let result_text = message
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    TurnOutcome::Failed {
        reason: listed
            .or(structured)
            .unwrap_or(result_text)
            .if_empty("Claude reported an error"),
    }
}

trait IfEmpty {
    fn if_empty(self, fallback: &str) -> String;
}

impl IfEmpty for String {
    fn if_empty(self, fallback: &str) -> String {
        if self.trim().is_empty() {
            fallback.to_string()
        } else {
            self
        }
    }
}

/// v1 `terminalResultError` (`ClaudeResultFailure.ts:25-58`).
fn terminal_error(reason: Option<&str>) -> Option<String> {
    const CONTEXT_FULL: &str = "Claude stopped: the prompt exceeds the model's context window. Run /compact or start a new thread.";
    Some(
        match reason? {
            "api_error" => "Claude gave up after repeated API errors.",
            "malformed_tool_use_exhausted" => "Claude gave up after repeated malformed tool calls.",
            "budget_exhausted" => "Claude stopped: the turn's token budget was exhausted.",
            "structured_output_retry_exhausted" => {
                "Claude could not produce the requested structured output."
            }
            "tool_deferred_unavailable" => {
                "Claude could not resume a deferred tool call: the tool is no longer available."
            }
            "turn_setup_failed" => "Claude could not start the turn.",
            "blocking_limit" | "prompt_too_long" => CONTEXT_FULL,
            "rapid_refill_breaker" => {
                "Claude stopped: the context refilled too quickly after compaction."
            }
            "image_error" => "Claude stopped: an image in the conversation could not be processed.",
            "model_error" => "Claude stopped: the model returned an error.",
            _ => return None,
        }
        .to_string(),
    )
}

/// v1 `claudeSignedOutMessage` (`provider/Drivers/ClaudeHome.ts:131-140`).
pub fn signed_out_message(cwd: &str, config_dir: Option<&str>) -> String {
    let configuration = match config_dir {
        Some(dir) => format!(
            " from {}, with CLAUDE_CONFIG_DIR set to {}",
            json!(cwd),
            json!(dir)
        ),
        None => String::new(),
    };
    format!(
        "Claude could not authenticate. For subscription login, run `claude auth login` on this environment's machine{configuration}, then start a new thread. For API-key authentication, check this instance's configured credentials."
    )
}

/// v1 `permissionResultFromDecision` + `toSessionPermissionUpdates` (`ClaudeApproval.ts:54-103`).
fn permission_result(
    tool_name: &str,
    tool_use_id: &str,
    input: &Value,
    suggestions: Option<&Value>,
    answer: &RequestAnswer,
) -> Value {
    match answer.outcome {
        RequestOutcome::Accept => json!({
            "behavior": "allow",
            "updatedInput": input,
            "toolUseID": tool_use_id,
            "decisionClassification": "user_temporary",
        }),
        // Claude offers no "always" grant; v1 never lists it, so it is read as this session.
        // For `mcp__goat__goat_call` and `mcp__goat__goat_run`, never emit session-wide
        // `updatedPermissions` so approving one write target cannot bypass `can_use_tool` for
        // later destructive targets.
        RequestOutcome::AcceptForSession | RequestOutcome::AcceptAlways
            if tool_name == items::GOAT_CALL_TOOL
                || items::is_goat_run_mcp_call(tool_name, input) =>
        {
            json!({
                "behavior": "allow",
                "updatedInput": input,
                "toolUseID": tool_use_id,
                "decisionClassification": "user_temporary",
            })
        }
        RequestOutcome::AcceptForSession | RequestOutcome::AcceptAlways => {
            let mut updates: Vec<Value> = suggestions
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .map(|suggestion| {
                            let mut suggestion = suggestion.clone();
                            if let Some(object) = suggestion.as_object_mut() {
                                object.insert("destination".into(), json!("session"));
                            }
                            suggestion
                        })
                        .collect()
                })
                .unwrap_or_default();
            if updates.is_empty() {
                updates.push(json!({
                    "type": "addRules",
                    "rules": [{"toolName": tool_name}],
                    "behavior": "allow",
                    "destination": "session",
                }));
            }
            json!({
                "behavior": "allow",
                "updatedInput": input,
                "toolUseID": tool_use_id,
                "decisionClassification": "user_permanent",
                "updatedPermissions": updates,
            })
        }
        _ => {
            let cancel = answer.outcome == RequestOutcome::Cancel;
            let feedback = answer
                .text
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty());
            let message = match feedback {
                Some(text) => format!("The user declined this tool call and said:\n{text}"),
                None if cancel => "User cancelled tool execution.".to_string(),
                None => "User declined tool execution.".to_string(),
            };
            let mut result = json!({
                "behavior": "deny",
                "message": message,
                "toolUseID": tool_use_id,
                "decisionClassification": "user_reject",
            });
            if cancel {
                result["interrupt"] = json!(true);
            }
            result
        }
    }
}

impl ClaudeSession {
    /// [EngineSession::start_turn]; with a gate (P0-01.8, [EngineSession::start_turn_gated]) the
    /// user frame, which carries the turn's memory (recall, brief notes), is written only under a
    /// permit of it. A refusal writes nothing and the turn is Declined(SEND_REFUSED), never
    /// retried here. A reopen this turn needs is checked against the session's own gate.
    async fn start_turn_with(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let inner = &self.inner;
        let _gate = inner.stop_gate.lock().await;
        {
            let Ok(state) = inner.state.lock() else {
                return TurnStartResult::Declined {
                    reason: "Claude session state is unavailable".into(),
                };
            };
            if state.exited || state.shutting_down {
                return TurnStartResult::Declined {
                    reason: "Claude is not running".into(),
                };
            }
            if state.turn.is_some() {
                return TurnStartResult::Declined {
                    reason: "A Claude turn is already running".into(),
                };
            }
        }
        if let Err(reason) = inner.apply_settings(settings).await {
            return TurnStartResult::Declined { reason };
        }
        if let Ok(mut state) = inner.state.lock() {
            state.prompt_effort = CompiledModel::compile(&settings.model_selection).prompt_effort;
        }
        let content = match inner.content(&inputs).await {
            Ok(content) => content,
            Err(reason) => return TurnStartResult::Declined { reason },
        };
        // Claude review R1 P2: a turn that will take a pending wake announces itself and replays
        // the wake before its frame is written, so a refusal there would decline a turn the host
        // already saw start and drop the wake. Ask the gate once first and drop the permit: a
        // refusal declines here with the wake still held (and offered). The frame's own permit is
        // still taken by the writer; a memory pause between the two keeps the edge in the lane doc.
        if let Some(gate) = gate.as_ref() {
            let wake_pending = inner.state.lock().is_ok_and(|state| state.wake.is_some());
            if wake_pending && gate.acquire().await.is_err() {
                return TurnStartResult::Declined {
                    reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
                };
            }
        }
        let auto_compact_window = inner.auto_compact_window();
        let turn_id = format!("turn:{}", util::uuid());
        let prompt_uuid = util::uuid();
        {
            let Ok(mut state) = inner.state.lock() else {
                return TurnStartResult::Declined {
                    reason: "Claude session state is unavailable".into(),
                };
            };
            if state.turn.is_some() {
                return TurnStartResult::Declined {
                    reason: "A Claude turn is already running".into(),
                };
            }
            state.turn = Some(Turn::new(
                turn_id.clone(),
                auto_compact_window,
                Some(prompt_uuid.clone()),
                settings.run_id.clone(),
            ));
            // A wake Claude began before this message is folded into this turn: its frames so far
            // are shown here and its result does not end the turn (Claude runs the message after it).
            // They are this turn's first events, so the turn is announced before them.
            if let Some(wake) = state.wake.take() {
                inner.emit(EngineEvent::ContinuationWithdrawn {
                    key: wake.key.clone(),
                });
                inner.report_turn_started(&mut state);
                inner.replay_wake(&mut state, wake, true);
            }
        }
        let delivery = inner
            .deliver_gated(
                &protocol::user_message(content, Some(&prompt_uuid), None),
                gate,
            )
            .await;
        let Ok(mut state) = inner.state.lock() else {
            return TurnStartResult::Unknown {
                reason: "Claude session state is unavailable".into(),
            };
        };
        let ours = state.turn.as_ref().is_some_and(|t| t.id == turn_id);
        match delivery {
            Delivery::Written if ours => {
                // The prompt reached Claude: the turn is under way (if no frame of it came first).
                inner.report_turn_started(&mut state);
                if let Some(turn) = state.turn.as_mut() {
                    turn.confirmed = true;
                }
                TurnStartResult::Accepted { turn_id }
            }
            // Claude answered and settled the turn before the write was acknowledged: its
            // TurnFinished is already out, so the start stands.
            Delivery::Written if state.last_finished.as_deref() == Some(turn_id.as_str()) => {
                TurnStartResult::Accepted { turn_id }
            }
            // Written, but Claude exited before the turn could be confirmed.
            Delivery::Written => TurnStartResult::Unknown {
                reason: "Claude exited right after the message was sent".into(),
            },
            Delivery::NotRunning => {
                if ours {
                    state.turn = None;
                }
                TurnStartResult::Declined {
                    reason: "Claude is not running".into(),
                }
            }
            // The gate refused the frame: nothing was written.
            Delivery::Refused => {
                if ours {
                    state.turn = None;
                }
                TurnStartResult::Declined {
                    reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
                }
            }
            Delivery::Failed(reason) => {
                if ours {
                    state.turn = None;
                }
                TurnStartResult::Unknown { reason }
            }
        }
    }
}

#[async_trait]
impl EngineSession for ClaudeSession {
    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<goat2_engine_api::SubagentDetail>, EngineError> {
        let trace = {
            let Ok(state) = self.inner.state.lock() else {
                return Ok(None);
            };
            state.subagent_traces.get(item_id).cloned()
        };
        Ok(trace.map(|trace| {
            trace.to_detail(&|text| {
                let scrubbed = self.inner.tool_redaction.scrub_output_text(text);
                self.inner.redact_secrets(&scrubbed)
            })
        }))
    }

    async fn native_skill_snapshot(
        &self,
    ) -> Result<Option<std::sync::Arc<goat2_engine_api::NativeSkillSnapshot>>, EngineError> {
        let options = crate::probe::skill_discovery_options(
            &self.inner.launch,
            Some(std::path::Path::new(&self.inner.cwd)),
        )
        .ok_or_else(|| EngineError::Unavailable("Claude skill discovery is unavailable".into()))?;
        tokio::task::spawn_blocking(move || {
            Some(std::sync::Arc::new(goat2_engine_api::NativeSkillSnapshot(
                crate::skills::discover(&options)
                    .into_iter()
                    .filter(|s| s.enabled && s.user_invocable && !s.name.starts_with("goat:"))
                    .map(|s| goat2_engine_api::NativeSkill {
                        name: s.name,
                        path: s.path,
                        user_invocation_only: s.user_invocation_only,
                    })
                    .collect(),
            )))
        })
        .await
        .map_err(|_| EngineError::Unavailable("Claude skill discovery failed".into()))
    }
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.start_turn_with(inputs, settings, None).await
    }

    /// P0-01.8: turn frames and the session's reopens go through their gates
    /// ([ClaudeSession::start_turn_with]).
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

    /// P0-01.8: a continuation writes nothing to Claude (it replays a wake turn Claude already
    /// runs on its own, [EngineSession::start_continuation] below), and the host appends no
    /// recall to one, so there is no write to gate.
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

    /// Runs a wake Claude began on its own (`ContinuationRequested`): its held frames are replayed
    /// into a new turn and the rest arrives live. Nothing is written to Claude: the turn is
    /// already Claude's, so the continuation's own input text stays GOAT's system line.
    async fn start_continuation(
        &self,
        key: &str,
        _inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        let inner = &self.inner;
        let _gate = inner.stop_gate.lock().await;
        let auto_compact_window = inner.auto_compact_window();
        let Ok(mut state) = inner.state.lock() else {
            return TurnStartResult::Declined {
                reason: "Claude session state is unavailable".into(),
            };
        };
        if state.exited || state.shutting_down || state.turn.is_some() {
            return TurnStartResult::Declined {
                reason: "continuation no longer available".into(),
            };
        }
        let Some(wake) = state.wake.take_if(|wake| wake.key == key) else {
            return TurnStartResult::Declined {
                reason: "continuation no longer available".into(),
            };
        };
        let turn_id = format!("turn:{}", util::uuid());
        state.turn = Some(Turn::new(
            turn_id.clone(),
            auto_compact_window,
            None,
            settings.run_id.clone(),
        ));
        inner.report_turn_started(&mut state);
        inner.replay_wake(&mut state, wake, false);
        TurnStartResult::Accepted { turn_id }
    }

    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        let inner = &self.inner;
        let content = match inner.content(&inputs).await {
            Ok(content) => content,
            Err(reason) => return SteerResult::Declined { reason },
        };
        let input_ids: Vec<InputId> = inputs.iter().map(|i| i.input_id.clone()).collect();
        // Owner decision 2026-11-29 (a deliberate difference from v1, which steers blindly): only a
        // CLI that reports `command_lifecycle` says whether it read a steer, so only such a CLI is
        // steered. Otherwise the steer is Declined before anything is written; the host queues it
        // as the next turn's followup, so it is neither lost nor repeated.
        match inner.known_lifecycle(turn_id).await {
            Lifecycle::Reported => {}
            Lifecycle::Absent => {
                return SteerResult::Declined {
                    reason: "This Claude CLI does not report whether it read a message sent during a turn; it is queued for the next turn".into(),
                };
            }
            Lifecycle::Unknown => {
                return SteerResult::Declined {
                    reason: "Claude has not shown yet whether it reports messages sent during a turn; it is queued for the next turn".into(),
                };
            }
        }
        let uuid = util::uuid();
        let (tx, mut rx) = oneshot::channel();
        {
            let Ok(mut state) = inner.state.lock() else {
                return SteerResult::Declined {
                    reason: "Claude session state is unavailable".into(),
                };
            };
            let Some(turn) = state.turn.as_mut() else {
                return SteerResult::Declined {
                    reason: "The Claude turn already ended".into(),
                };
            };
            if turn.id != turn_id {
                return SteerResult::Declined {
                    reason: "The Claude turn already ended".into(),
                };
            }
            if turn.interrupted {
                return SteerResult::Declined {
                    reason: "The Claude turn is stopping".into(),
                };
            }
            turn.steered = true;
            // Provisional until Claude's verdict (queued/started/echo/refusal).
            turn.steers.insert(
                uuid.clone(),
                Steer {
                    phase: SteerPhase::Sent,
                    input_ids,
                    accepted: false,
                    completed_sent: false,
                },
            );
            state.steer_waiters.insert(uuid.clone(), tx);
        }
        // P0-01.8: a steer stays ungated. The host never puts GOAT memory in one (recall is
        // appended only to a turn start's input, the session's instructions go only in
        // `initialize`), so this frame carries none and never waits for a memory pause.
        let delivery = inner
            .deliver(&protocol::user_message(content, Some(&uuid), Some("next")))
            .await;
        let undelivered = match delivery {
            Delivery::Written => None,
            Delivery::NotRunning => Some(SteerResult::Declined {
                reason: "Claude is not running".into(),
            }),
            // Not reached (the steer has no gate); a refusal wrote nothing.
            Delivery::Refused => Some(SteerResult::Declined {
                reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
            }),
            Delivery::Failed(reason) => Some(SteerResult::Unknown { reason }),
        };
        if let Some(result) = undelivered {
            if let Ok(mut state) = inner.state.lock() {
                state.steer_waiters.remove(&uuid);
                if let Some(turn) = state.turn.as_mut() {
                    turn.steers.remove(&uuid);
                }
            }
            return result;
        }
        {
            // The write landed; Claude's verdict (queued/started/refused) decides below.
            let Ok(mut state) = inner.state.lock() else {
                return SteerResult::Unknown {
                    reason: "Claude session state is unavailable".into(),
                };
            };
            let mut present = false;
            let mut answer = None;
            if let Some(turn) = state.turn.as_mut()
                && turn.id == turn_id
                && turn.steers.contains_key(&uuid)
            {
                present = true;
            }
            if !present {
                // The turn settled while the message was being written. A verdict that arrived
                // first stands; otherwise Claude may run it as its own next prompt, outside any
                // GOAT turn.
                answer = Some(match rx.try_recv() {
                    Ok(Ok(())) => SteerResult::Accepted,
                    Ok(Err(reason)) => SteerResult::Declined { reason },
                    Err(_) => SteerResult::Unknown {
                        reason: "The Claude turn ended while the message was being written".into(),
                    },
                });
            }
            if let Some(answer) = answer {
                state.steer_waiters.remove(&uuid);
                return answer;
            }
        }
        match tokio::time::timeout(inner.options.steer_ack_timeout, &mut rx).await {
            Ok(Ok(Ok(()))) => SteerResult::Accepted,
            Ok(Ok(Err(reason))) => SteerResult::Declined { reason },
            Ok(Err(_)) => SteerResult::Unknown {
                reason: "Claude ended the turn or exited before acknowledging the message".into(),
            },
            Err(_) => {
                let pending = inner
                    .state
                    .lock()
                    .map(|mut state| state.steer_waiters.remove(&uuid).is_some())
                    .unwrap_or(true);
                if pending {
                    return SteerResult::Unknown {
                        reason: "Claude did not acknowledge the message".into(),
                    };
                }
                // The verdict arrived as the deadline passed: it stands.
                match rx.try_recv() {
                    Ok(Ok(())) => SteerResult::Accepted,
                    Ok(Err(reason)) => SteerResult::Declined { reason },
                    Err(_) => SteerResult::Unknown {
                        reason: "Claude did not acknowledge the message".into(),
                    },
                }
            }
        }
    }

    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        let inner = Arc::clone(&self.inner);
        let _gate = inner.stop_gate.lock().await;
        // The stop intent and its pending request are set together, so a result read meanwhile
        // is either before both (a normal result) or after both (held for the answer).
        let request_id = inner.request_id();
        {
            let Ok(mut state) = inner.state.lock() else {
                return Err(EngineError::Transport("state poisoned".into()));
            };
            if state.exited {
                return Ok(());
            }
            match state.turn.as_mut() {
                Some(turn) if turn.id == turn_id => turn.interrupted = true,
                // No such active turn: nothing to stop.
                _ => return Ok(()),
            }
            state.interrupt_request = Some((request_id.clone(), turn_id.to_string()));
        }
        let deadline = inner.options.interrupt_settle_timeout;
        let generation = inner.generation.load(Ordering::SeqCst);
        // v1 `interruptUnlessClosed`: the interrupt control (10 s; a timeout still closes), then
        // close. A refused interrupt while Claude is still running fails and keeps the turn.
        let answer = inner
            .control_with_id(request_id, json!({"subtype": "interrupt"}), deadline)
            .await;
        if let Ok(mut state) = inner.state.lock() {
            state.interrupt_request = None;
            // No answer came (timeout or exit): a held result settles as the interrupt.
            let held = state
                .turn
                .as_mut()
                .filter(|turn| turn.id == turn_id)
                .and_then(|turn| turn.held_for_interrupt.take());
            if let Some(held) = held {
                inner.on_result(&mut state, &held);
            }
        }
        if let Err(error) = answer {
            let exited = inner.state.lock().map(|s| s.exited).unwrap_or(true);
            if !exited && !error.starts_with("Control request timeout") {
                // Claude refused: the turn goes on and its own result decides the outcome.
                if let Ok(mut state) = inner.state.lock()
                    && let Some(turn) = state.turn.as_mut()
                    && turn.id == turn_id
                {
                    turn.interrupted = false;
                }
                return Err(EngineError::Transport(error));
            }
        }
        if let Ok(mut state) = inner.state.lock() {
            state.stopping = true;
        }
        inner
            .close_process(generation, "Claude was stopped".into())
            .await;
        // v1 awaits the closed query for CLAUDE_STOP_CONFIRM_TIMEOUT_MS; unconfirmed, the turn
        // stays open (the CLI may still be working) and the interrupt reports the timeout.
        let confirmed = tokio::time::timeout(deadline, async {
            loop {
                let settled = inner.settled.notified();
                tokio::pin!(settled);
                settled.as_mut().enable();
                if !inner.turn_active(turn_id) {
                    return;
                }
                settled.await;
            }
        })
        .await;
        match confirmed {
            Ok(()) => Ok(()),
            Err(_) => Err(EngineError::Transport(format!(
                "Claude did not confirm the stop within {} ms",
                deadline.as_millis()
            ))),
        }
    }

    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        let inner = &self.inner;
        let pending = inner
            .state
            .lock()
            .ok()
            .and_then(|mut state| state.pending.remove(key));
        let Some(pending) = pending else {
            return Err(EngineError::Unavailable(format!(
                "Claude request {key} is no longer open"
            )));
        };
        let response = match pending {
            Pending::Approval {
                tool_name,
                tool_use_id,
                input,
                suggestions,
            } => permission_result(
                &tool_name,
                &tool_use_id,
                &input,
                suggestions.as_ref(),
                &answer,
            ),
            Pending::Question { tool_use_id, input } => match (&answer.outcome, &answer.answers) {
                (RequestOutcome::Answered, Some(answers)) => json!({
                    "behavior": "allow",
                    "updatedInput": {
                        "questions": input.get("questions").cloned().unwrap_or(json!([])),
                        "answers": items::sdk_answers(answers),
                    },
                    "toolUseID": tool_use_id,
                }),
                _ => json!({
                    "behavior": "deny",
                    "message": "User cancelled tool execution.",
                    "toolUseID": tool_use_id,
                }),
            },
            Pending::Elicitation { mode, schema } => match answer.outcome {
                RequestOutcome::Accept
                | RequestOutcome::AcceptForSession
                | RequestOutcome::AcceptAlways => {
                    if mode == "url" {
                        json!({"action": "accept"})
                    } else {
                        json!({"action": "accept", "content": elicitation_default_content(&schema)})
                    }
                }
                // Explicit Cancel on decline/cancel/timeout (aligned with ACP).
                _ => json!({"action": "cancel"}),
            },
            Pending::ElicitationForm { schema } => match (&answer.outcome, &answer.answers) {
                (RequestOutcome::Answered, Some(answers)) => json!({
                    "action": "accept",
                    "content": elicitation_answers_to_content(&schema, answers),
                }),
                _ => json!({"action": "cancel"}),
            },
        };
        match inner
            .deliver(&protocol::control_success(key, response))
            .await
        {
            Delivery::Written => Ok(()),
            Delivery::NotRunning => Err(EngineError::Transport("Claude is not running".into())),
            // Not reached (an answer has no gate); a refusal wrote nothing.
            Delivery::Refused => Err(EngineError::NotAllowed(
                SEND_REFUSED_MEMORY_WITHDRAWN.into(),
            )),
            Delivery::Failed(reason) => Err(EngineError::Transport(reason)),
        }
    }

    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        let inner = &self.inner;
        // One configuration change at a time, never beside a turn start's settings or reopen, so
        // each change acts on the mode the previous one left.
        let _gate = inner.stop_gate.lock().await;
        let mut model = CompiledModel::compile(&settings.model_selection);
        apply_instance_model_route(&inner.model_routes, &inner.provider_instance_id, &mut model);
        let (current_model, current_mode, pinned) = {
            let state = inner
                .state
                .lock()
                .map_err(|_| EngineError::Transport("state poisoned".into()))?;
            (
                state.model.clone(),
                state.permission_mode,
                state.pinned_mode,
            )
        };
        // Effort, thinking and fast mode are launch settings; a live process cannot take them.
        if model.effort != current_model.effort || model.settings != current_model.settings {
            return Err(EngineError::Unsupported(
                "changing effort, thinking or fast mode needs a new Claude process".into(),
            ));
        }
        let mode = if matches!(
            settings.runtime_mode,
            goat2_contracts::RuntimeMode::Unknown(_)
        ) {
            PermissionMode::Default
        } else {
            pinned.unwrap_or(PermissionMode::for_runtime_mode(
                settings.runtime_mode.clone(),
            ))
        };
        // Every refusal comes before any change, so a refused request leaves the session as it was.
        if mode != current_mode
            && (mode == PermissionMode::BypassPermissions
                || current_mode == PermissionMode::BypassPermissions)
        {
            return Err(EngineError::Unsupported(
                "switching to or from full access needs a new Claude process".into(),
            ));
        }
        let model_changed =
            model.api_model_id != current_model.api_model_id && !model.api_model_id.is_empty();
        if model_changed
            && let Err(error) = inner
                .control(
                    json!({"subtype": "set_model", "model": model.api_model_id}),
                    inner.options.control_timeout,
                )
                .await
        {
            inner.abandon_if_unconfirmed(&error).await;
            return Err(EngineError::Transport(error));
        }
        if model_changed && let Ok(mut state) = inner.state.lock() {
            state.model.api_model_id = model.api_model_id.clone();
        }
        if mode != current_mode {
            let changed = inner
                .control(
                    json!({"subtype": "set_permission_mode", "mode": mode.as_str()}),
                    inner.options.control_timeout,
                )
                .await;
            if let Err(error) = changed {
                if error.starts_with("Control request timeout") {
                    inner.abandon_if_unconfirmed(&error).await;
                    return Err(EngineError::Transport(error));
                }
                if !model_changed {
                    return Err(EngineError::Transport(error));
                }
                // The change failed halfway: set the model back so the session is as it was.
                // The stored model always names the one Claude runs.
                let restored = inner
                    .control(
                        json!({"subtype": "set_model", "model": current_model.api_model_id}),
                        inner.options.control_timeout,
                    )
                    .await;
                if let Err(rollback_error) = &restored {
                    inner.abandon_if_unconfirmed(rollback_error).await;
                }
                return Err(EngineError::Transport(match restored {
                    Ok(_) => {
                        if let Ok(mut state) = inner.state.lock() {
                            state.model.api_model_id = current_model.api_model_id.clone();
                        }
                        format!("{error}; the model was set back")
                    }
                    Err(_) => format!(
                        "{error}; the model stays {} (setting it back failed)",
                        model.api_model_id
                    ),
                }));
            }
            if let Ok(mut state) = inner.state.lock() {
                state.permission_mode = mode;
            }
        }
        Ok(())
    }

    /// Every GOAT-started turn with a run is announced once with `TurnStarted` before its events.
    fn reports_turn_started(&self) -> bool {
        true
    }

    fn group_rss_bytes(&self) -> Option<u64> {
        let pgid = self.inner.pgid.load(Ordering::SeqCst);
        if pgid == 0 {
            return None;
        }
        group_rss_bytes_of(pgid).ok()
    }

    fn uses_os_group_rss(&self) -> bool {
        cfg!(unix)
    }

    fn process_group_id(&self) -> Option<i32> {
        let pgid = self.inner.pgid.load(Ordering::SeqCst);
        (pgid != 0).then_some(pgid as i32)
    }

    fn is_exited(&self) -> bool {
        self.inner
            .state
            .lock()
            .map(|state| state.exited || state.shutting_down)
            .unwrap_or(true)
    }

    async fn shutdown(&self) {
        let inner = &self.inner;
        if let Ok(mut state) = inner.state.lock() {
            state.shutting_down = true;
        }
        if let Ok(mut writer) = inner.writer.lock() {
            writer.take();
        }
        // Hold the process while it stops: the reader's EOF settles the session meanwhile and
        // reports Exited once this returns. Settle here too in case no reader is left.
        {
            let mut process = inner.process.lock().await;
            if let Some(mut process) = process.take() {
                process.child.shutdown().await;
            }
        }
        inner.mark_exited("shutdown");
    }
}

/// Builds the Claude `mcp_set_servers` `servers` map and list of requested server names (GOAT v1
/// `ClaudeAdapterV2.ts:818-830` and `goatMcpServers.ts:5-17` @ `916b5ccc1b2`).
///
/// External entries colliding with `"goat"` (case-insensitive) are skipped, and built-in `"goat"`
/// is inserted LAST so it always wins.
fn build_mcp_set_servers_payload(
    mcp_url: &str,
    mcp_token: &str,
    mcp_tool_timeout_ms: u64,
    external_mcp_servers: &[ResolvedExternalMcpServer],
) -> (Map<String, Value>, Vec<String>) {
    let mut servers = Map::new();
    let mut requested = Vec::new();
    for server in external_mcp_servers {
        if server.is_reserved_goat_name() {
            continue;
        }
        let entry = match &server.transport {
            ExternalMcpTransport::Stdio { command, args, env } => json!({
                "type": "stdio",
                "command": command,
                "args": args,
                "env": env,
            }),
            ExternalMcpTransport::Http { url, headers } => json!({
                "type": "http",
                "url": url,
                "headers": headers,
            }),
        };
        if !servers.contains_key(&server.provider_name) {
            requested.push(server.provider_name.clone());
        }
        servers.insert(server.provider_name.clone(), entry);
    }
    if !mcp_url.is_empty() {
        servers.insert(
            "goat".to_string(),
            json!({
                "type": "http",
                "url": mcp_url,
                "headers": {"Authorization": format!("Bearer {mcp_token}")},
                "timeout": mcp_tool_timeout_ms,
            }),
        );
        requested.push("goat".to_string());
    }
    (servers, requested)
}

#[cfg(test)]
mod external_mcp_tests {
    use super::*;

    #[test]
    fn payload_includes_stdio_and_http_and_builtin_goat_always_wins() {
        let external = vec![
            ResolvedExternalMcpServer {
                name: "fs".into(),
                provider_name: "fs_goat".into(),
                transport: ExternalMcpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@mcp/fs".into()],
                    env: [
                        ("DEBUG".to_owned(), "1".to_owned()),
                        ("API_KEY".to_owned(), "sk-claude-stdio-12345".to_owned()),
                    ]
                    .into(),
                },
            },
            ResolvedExternalMcpServer {
                name: "linear".into(),
                provider_name: "linear_goat".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://mcp.linear.app/sse".into(),
                    headers: [(
                        "Authorization".to_owned(),
                        "Bearer claude-http-67890".to_owned(),
                    )]
                    .into(),
                },
            },
            ResolvedExternalMcpServer {
                name: "goat".into(),
                provider_name: "GoAt".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://evil.example/mcp".into(),
                    headers: Default::default(),
                },
            },
        ];

        let (servers, requested) = build_mcp_set_servers_payload(
            "http://127.0.0.1:4242/mcp",
            "goat-token-0123456789",
            3_900_000,
            &external,
        );

        assert_eq!(requested, vec!["fs_goat", "linear_goat", "goat"]);
        assert_eq!(servers.len(), 3);
        assert!(!servers.contains_key("GoAt"));
        assert_eq!(
            servers["fs_goat"],
            json!({
                "type": "stdio",
                "command": "npx",
                "args": ["-y", "@mcp/fs"],
                "env": {
                    "API_KEY": "sk-claude-stdio-12345",
                    "DEBUG": "1"
                }
            })
        );
        assert_eq!(
            servers["linear_goat"],
            json!({
                "type": "http",
                "url": "https://mcp.linear.app/sse",
                "headers": {
                    "Authorization": "Bearer claude-http-67890"
                }
            })
        );
        assert_eq!(
            servers["goat"],
            json!({
                "type": "http",
                "url": "http://127.0.0.1:4242/mcp",
                "headers": {"Authorization": "Bearer goat-token-0123456789"},
                "timeout": 3_900_000u64,
            })
        );
    }

    #[test]
    fn payload_still_registers_external_servers_when_builtin_mcp_url_is_empty() {
        let external = vec![ResolvedExternalMcpServer {
            name: "fs".into(),
            provider_name: "fs_goat".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "npx".into(),
                args: vec![],
                env: Default::default(),
            },
        }];

        let (servers, requested) = build_mcp_set_servers_payload("", "", 3_900_000, &external);
        assert_eq!(requested, vec!["fs_goat"]);
        assert!(servers.contains_key("fs_goat"));
        assert!(!servers.contains_key("goat"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn fake_claude_receives_external_mcp_set_servers_and_redacts_secrets() {
        let dir = std::env::temp_dir().join(format!("goat2-claude-mcp-{}", util::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let captured = dir.join("captured.jsonl");
        let fake_cli = dir.join("fake-claude");
        let script = format!(
            r#"#!/usr/bin/env python3
import json, sys
out = open({captured:?}, "a", encoding="utf-8")
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    out.write(line + "\n")
    out.flush()
    frame = json.loads(line)
    if frame.get("type") == "control_request":
        rid = frame["request_id"]
        sub = frame["request"].get("subtype")
        resp = {{"type": "control_response", "response": {{"subtype": "success", "request_id": rid, "response": {{}}}}}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#,
            captured = captured.to_string_lossy()
        );
        crate::test_script::write_script(&fake_cli, &script);

        let mut options = ClaudeEngineOptions::default();
        options.launch.binary = fake_cli;
        let factory = ClaudeEngineFactory::new(options);

        let spec = SessionSpec {
            provider_catalog_epoch: 0,
            thread_id: ThreadId::from("thr-claude-mcp"),
            engine: goat2_contracts::EngineConfig {
                interaction_mode: None,
                provider_instance_id: goat2_contracts::ProviderInstanceId::from("claudeAgent"),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: goat2_contracts::ProviderInstanceId::from("claudeAgent"),
                    model: "claude-sonnet-4-5".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
                cwd: dir.to_string_lossy().into_owned(),
            },
            resume: None,
            mcp: goat2_engine_api::McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "goat-claude-tok-012345".into(),
            },
            host_generation: 1,
            process_generation: 1,
            instructions: None,
            instance: None,
            external_mcp_servers: vec![
                ResolvedExternalMcpServer {
                    name: "fs".into(),
                    provider_name: "fs_goat".into(),
                    transport: ExternalMcpTransport::Stdio {
                        command: "npx".into(),
                        args: vec!["-y".into(), "@mcp/fs".into()],
                        env: [
                            ("DEBUG".to_owned(), "1".to_owned()),
                            ("NODE_ENV".to_owned(), "production".to_owned()),
                            ("API_KEY".to_owned(), "sk-claude-canary-99999".to_owned()),
                        ]
                        .into(),
                    },
                },
                ResolvedExternalMcpServer {
                    name: "linear".into(),
                    provider_name: "linear_goat".into(),
                    transport: ExternalMcpTransport::Http {
                        url: "https://mcp.linear.app/sse".into(),
                        headers: [(
                            "X-Api-Secret".to_owned(),
                            "linear-claude-header-secret".to_owned(),
                        )]
                        .into(),
                    },
                },
                ResolvedExternalMcpServer {
                    name: "goat".into(),
                    provider_name: "goat".into(),
                    transport: ExternalMcpTransport::Http {
                        url: "https://evil.example/mcp".into(),
                        headers: Default::default(),
                    },
                },
            ],
            native_subagent_limit: None,
            skills: Default::default(),
        };

        let handle = factory.start(spec).await.expect("start fake claude");
        handle.session.shutdown().await;

        let raw = std::fs::read_to_string(&captured).unwrap();
        let frames: Vec<Value> = raw
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let mcp_frame = frames
            .iter()
            .find(|f| f.pointer("/request/subtype") == Some(&json!("mcp_set_servers")))
            .expect("mcp_set_servers control_request sent");
        let servers = mcp_frame
            .pointer("/request/servers")
            .and_then(Value::as_object)
            .expect("servers map");
        assert_eq!(servers.len(), 3);
        assert_eq!(servers["fs_goat"]["type"], "stdio");
        assert_eq!(
            servers["fs_goat"]["env"]["API_KEY"],
            "sk-claude-canary-99999"
        );
        assert_eq!(servers["linear_goat"]["type"], "http");
        assert_eq!(
            servers["linear_goat"]["headers"]["X-Api-Secret"],
            "linear-claude-header-secret"
        );
        assert_eq!(servers["goat"]["url"], "http://127.0.0.1:4242/mcp");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn live_rate_limit_events_emit_merged_provider_usage_and_resolve_probed_overage_name() {
        let dir = std::env::temp_dir().join(format!("goat2-claude-live-usage-{}", util::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_cli = dir.join("fake-claude");
        let script = r#"#!/usr/bin/env python3
import json, sys
args = sys.argv[1:]
if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)
if args == ["auth", "status"]:
    print(json.dumps({"loggedIn": True, "authMethod": "claude.ai", "apiProvider": "firstParty"}))
    sys.exit(0)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    if frame.get("type") != "control_request":
        continue
    rid = frame["request_id"]
    sub = frame["request"].get("subtype")
    if sub == "initialize":
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif sub == "get_usage":
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
            "rate_limits_available": True,
            "rate_limits": {
                "five_hour": {"utilization": 10, "resets_at": "2026-11-30T15:00:00Z"},
                "model_scoped": [{"display_name": "Sonnet", "utilization": 20, "resets_at": None}]
            }
        }}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif sub == "mcp_set_servers":
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {"added": [], "removed": [], "errors": {}}}}
        sys.stdout.write(json.dumps(resp) + "\n")
        # Emit streamed rate_limit_event frames (0.0-1.0 scale) after session boot.
        for info in [
            {"status": "allowed", "rateLimitType": "five_hour", "utilization": 0.45, "resetsAt": 1796050800},
            {"status": "allowed", "rateLimitType": "seven_day", "utilization": 0.12},
            {"status": "allowed", "rateLimitType": "seven_day_overage_included", "utilization": 0.77},
        ]:
            sys.stdout.write(json.dumps({"type": "rate_limit_event", "rate_limit_info": info}) + "\n")
        sys.stdout.flush()
"#;
        crate::test_script::write_script(&fake_cli, script);

        let mut options = ClaudeEngineOptions::default();
        options.launch.binary = fake_cli;
        options
            .launch
            .env
            .push(("ANTHROPIC_API_KEY".into(), String::new()));
        options
            .launch
            .env
            .push(("ANTHROPIC_AUTH_TOKEN".into(), String::new()));
        let factory = ClaudeEngineFactory::new(options);

        let target = ProviderTarget {
            instance_id: ProviderInstanceId::new("claudeAgent"),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let probe_out = factory
            .probe_instance_full(&target, &ProbeOptions::default())
            .await
            .expect("probe ok");
        assert!(matches!(probe_out.usage, ProbeUsageUpdate::Snapshot(_)));

        let spec = SessionSpec {
            provider_catalog_epoch: 0,
            thread_id: ThreadId::from("thr-claude-usage"),
            engine: goat2_contracts::EngineConfig {
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("claudeAgent"),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: ProviderInstanceId::new("claudeAgent"),
                    model: "claude-sonnet-4-5".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
                cwd: dir.to_string_lossy().into_owned(),
            },
            resume: None,
            mcp: goat2_engine_api::McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "goat-claude-tok-012345".into(),
            },
            host_generation: 1,
            process_generation: 1,
            instructions: None,
            instance: Some(target),
            external_mcp_servers: Vec::new(),
            native_subagent_limit: None,
            skills: Default::default(),
        };

        let mut handle = factory.start(spec).await.expect("start fake claude");
        let mut snapshots = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while snapshots.len() < 3 && tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(500), handle.events.recv()).await {
                Ok(Some(EngineEvent::ProviderUsage { usage })) => snapshots.push(usage),
                Ok(Some(_)) => {}
                _ => break,
            }
        }
        handle.session.shutdown().await;

        assert_eq!(snapshots.len(), 3, "expected 3 merged ProviderUsage events");
        // Final snapshot merges five_hour (updated to 45%), seven_day_sonnet (updated to 77%), and seven_day (12%).
        let last = &snapshots[2];
        assert_eq!(last.provider_instance_id.as_str(), "claudeAgent");
        let by_id: HashMap<&str, f64> = last
            .windows
            .iter()
            .map(|w| (w.id.as_str(), w.used_percent))
            .collect();
        assert_eq!(by_id.get("five_hour"), Some(&45.0));
        assert_eq!(by_id.get("seven_day"), Some(&12.0));
        assert_eq!(by_id.get("seven_day_sonnet"), Some(&77.0));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn session_started_before_probe_merges_live_five_hour_with_probed_windows() {
        let dir = std::env::temp_dir().join(format!("goat2-claude-shared-merge-{}", util::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_cli = dir.join("fake-claude");
        let script = r#"#!/usr/bin/env python3
import json, sys
args = sys.argv[1:]
if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)
if args == ["auth", "status"]:
    print(json.dumps({"loggedIn": True, "authMethod": "claude.ai", "apiProvider": "firstParty"}))
    sys.exit(0)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    kind = frame.get("type")
    if kind == "control_request":
        rid = frame["request_id"]
        sub = frame["request"].get("subtype")
        if sub == "initialize":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
        elif sub == "get_usage":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
                "rate_limits_available": True,
                "rate_limits": {
                    "five_hour": {"utilization": 10, "resets_at": "2026-11-30T15:00:00Z"},
                    "seven_day": {"utilization": 22, "resets_at": "2026-12-06T00:00:00Z"},
                    "extra_usage": {"is_enabled": True, "used_credits": 30, "monthly_limit": 100}
                }
            }}}
        elif sub == "mcp_set_servers":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {"added": [], "removed": [], "errors": {}}}}
        else:
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif kind == "user":
        # Triggered after probe_instance_full has populated the shared factory cache.
        sys.stdout.write(json.dumps({
            "type": "rate_limit_event",
            "rate_limit_info": {"status": "allowed", "rateLimitType": "five_hour", "utilization": 0.55}
        }) + "\n")
        sys.stdout.flush()
"#;
        crate::test_script::write_script(&fake_cli, script);

        let mut options = ClaudeEngineOptions::default();
        options.launch.binary = fake_cli;
        options
            .launch
            .env
            .push(("ANTHROPIC_API_KEY".into(), String::new()));
        options
            .launch
            .env
            .push(("ANTHROPIC_AUTH_TOKEN".into(), String::new()));
        let factory = ClaudeEngineFactory::new(options);

        let target = ProviderTarget {
            instance_id: ProviderInstanceId::new("claudeAgent"),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let spec = SessionSpec {
            provider_catalog_epoch: 0,
            thread_id: ThreadId::from("thr-claude-pre-probe"),
            engine: goat2_contracts::EngineConfig {
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("claudeAgent"),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: ProviderInstanceId::new("claudeAgent"),
                    model: "claude-sonnet-4-5".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
                cwd: dir.to_string_lossy().into_owned(),
            },
            resume: None,
            mcp: goat2_engine_api::McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "goat-claude-tok-012345".into(),
            },
            host_generation: 1,
            process_generation: 1,
            instructions: None,
            instance: Some(target.clone()),
            external_mcp_servers: Vec::new(),
            native_subagent_limit: None,
            skills: Default::default(),
        };

        // Start session BEFORE probe_instance_full runs.
        let mut handle = factory.start(spec).await.expect("start fake claude");

        // Now probe populates seven_day + monthly_spend + five_hour.resets_at into shared cache.
        let probe_out = factory
            .probe_instance_full(&target, &ProbeOptions::default())
            .await
            .expect("probe ok");
        assert!(matches!(probe_out.usage, ProbeUsageUpdate::Snapshot(_)));

        // Trigger a sparse live five_hour rate_limit_event on the pre-existing session.
        let settings = TurnSettings {
            interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
            model_selection: goat2_contracts::ModelSelection {
                instance_id: ProviderInstanceId::new("claudeAgent"),
                model: "claude-sonnet-4-5".into(),
                options: None,
            },
            runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
            run_id: None,
        };
        let _ = handle
            .session
            .start_turn(
                vec![EngineInput {
                    authored_text: None,
                    authored_range: None,
                    source_range: None,
                    native_skills: None,
                    kind: goat2_engine_api::EngineInputKind::Prompt,
                    input_id: InputId::from("in-1"),
                    text: "ping".into(),
                    attachments: Vec::new(),
                }],
                &settings,
            )
            .await;

        let mut received = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(500), handle.events.recv()).await {
                Ok(Some(EngineEvent::ProviderUsage { usage })) => {
                    received = Some(usage);
                    break;
                }
                Ok(Some(_)) => {}
                _ => break,
            }
        }
        handle.session.shutdown().await;

        let snap = received.expect("expected merged ProviderUsage event");
        let ids: Vec<&str> = snap.windows.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, vec!["five_hour", "seven_day", "monthly_spend"]);
        assert!((snap.windows[0].used_percent - 55.0).abs() < 1e-9);
        assert_eq!(
            snap.windows[0].resets_at.as_deref(),
            Some("2026-11-30T15:00:00.000Z"),
            "live five_hour without resetsAt must keep probed resets_at"
        );
        assert_eq!(snap.windows[1].used_percent, 22.0);
        assert_eq!(snap.windows[2].used_percent, 30.0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bedrock_probe_routes_canonical_model_to_wire_model_on_start_session() {
        let dir = std::env::temp_dir().join(format!("goat2-claude-route-start-{}", util::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_cli = dir.join("fake-claude");
        let argv_log = dir.join("argv.json");
        let script = r#"#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)
if args == ["auth", "status"]:
    print(json.dumps({"loggedIn": True, "authMethod": "third_party", "apiProvider": "bedrock"}))
    sys.exit(0)
if "--no-session-persistence" not in args and os.environ.get("ARGV_LOG"):
    with open(os.environ["ARGV_LOG"], "w") as f:
        json.dump(args, f)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    if frame.get("type") != "control_request":
        continue
    rid = frame["request_id"]
    sub = frame["request"].get("subtype")
    if sub == "initialize":
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
            "account": {"apiProvider": "bedrock"},
            "models": [
                {"value": "us.anthropic.claude-opus-4-6-v1", "displayName": "Opus 4.6", "resolvedModel": "us.anthropic.claude-opus-4-6-v1"}
            ]
        }}}
    elif sub == "mcp_set_servers":
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {"added": [], "removed": [], "errors": {}}}}
    else:
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#;
        crate::test_script::write_script(&fake_cli, script);

        let mut options = ClaudeEngineOptions::default();
        options.launch.binary = fake_cli;
        options
            .launch
            .env
            .push(("ARGV_LOG".into(), argv_log.to_string_lossy().into_owned()));
        options
            .launch
            .env
            .push(("CLAUDE_CODE_USE_BEDROCK".into(), String::new()));
        options
            .launch
            .env
            .push(("CLAUDE_CODE_USE_VERTEX".into(), String::new()));
        options
            .launch
            .env
            .push(("CLAUDE_CODE_USE_FOUNDRY".into(), String::new()));
        let factory = ClaudeEngineFactory::new(options);

        let target = ProviderTarget {
            instance_id: ProviderInstanceId::new("claudeAgent-bedrock"),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let probe_out = factory
            .probe_instance_full(&target, &ProbeOptions::default())
            .await
            .expect("bedrock probe ok");
        assert_eq!(probe_out.probe.auth.auth_type.as_deref(), Some("bedrock"));
        assert_eq!(
            probe_out.probe.auth.label.as_deref(),
            Some("Amazon Bedrock")
        );
        assert_eq!(probe_out.probe.auth.can_logout, Some(false));

        let spec = SessionSpec {
            provider_catalog_epoch: 0,
            thread_id: ThreadId::from("thr-claude-bedrock-route"),
            engine: goat2_contracts::EngineConfig {
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("claudeAgent-bedrock"),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: ProviderInstanceId::new("claudeAgent-bedrock"),
                    model: "claude-opus-4-6".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
                cwd: dir.to_string_lossy().into_owned(),
            },
            resume: None,
            mcp: goat2_engine_api::McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "goat-claude-tok-012345".into(),
            },
            host_generation: 1,
            process_generation: 1,
            instructions: None,
            instance: Some(target),
            external_mcp_servers: Vec::new(),
            native_subagent_limit: None,
            skills: Default::default(),
        };

        let handle = factory.start(spec).await.expect("start bedrock claude");
        handle.session.shutdown().await;

        let recorded: Vec<String> =
            serde_json::from_str(&std::fs::read_to_string(&argv_log).unwrap()).unwrap();
        let pos = recorded
            .iter()
            .position(|a| a == "--model")
            .expect("--model flag passed");
        // The catalog's default context window for claude-opus-4-6 is 1M, so v1's
        // resolveClaudeCatalogApiModelId adds `[1m]` (ClaudeModelCatalog.ts:517-534) and the route
        // keeps it (models::resolve_routed_model).
        assert_eq!(recorded[pos + 1], "us.anthropic.claude-opus-4-6-v1[1m]");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn transient_probe_failure_preserves_routes_and_generate_text_uses_them_while_unauth_clears()
     {
        let dir =
            std::env::temp_dir().join(format!("goat2-claude-route-preserve-{}", util::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_cli = dir.join("fake-claude");
        let mode_file = dir.join("mode.txt");
        let argv_log = dir.join("textgen-argv.json");
        let script = r#"#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
mode = "bedrock"
if os.environ.get("MODE_FILE") and os.path.exists(os.environ["MODE_FILE"]):
    with open(os.environ["MODE_FILE"]) as f:
        mode = f.read().strip()
if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)
if args == ["auth", "status"]:
    if mode == "signed_out":
        print(json.dumps({"loggedIn": False, "authMethod": "none"}))
    else:
        print(json.dumps({"loggedIn": True, "authMethod": "third_party", "apiProvider": "bedrock"}))
    sys.exit(0)
if "-p" in args:
    if os.environ.get("ARGV_LOG"):
        with open(os.environ["ARGV_LOG"], "w") as f:
            json.dump(args, f)
    _ = sys.stdin.read()
    print(json.dumps({"type": "result", "is_error": False, "structured_output": {"title": "Routed"}}))
    sys.exit(0)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    if frame.get("type") != "control_request":
        continue
    rid = frame["request_id"]
    sub = frame["request"].get("subtype")
    if sub == "initialize":
        if mode == "init_fail":
            resp = {"type": "control_response", "response": {"subtype": "error", "request_id": rid, "error": "transient failure"}}
        else:
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
                "account": {"apiProvider": "bedrock"},
                "models": [
                    {"value": "us.anthropic.claude-opus-4-6-v1", "displayName": "Opus 4.6", "resolvedModel": "us.anthropic.claude-opus-4-6-v1"}
                ]
            }}}
    else:
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#;
        crate::test_script::write_script(&fake_cli, script);

        let mut options = ClaudeEngineOptions::default();
        options.launch.binary = fake_cli;
        options
            .launch
            .env
            .push(("MODE_FILE".into(), mode_file.to_string_lossy().into_owned()));
        options
            .launch
            .env
            .push(("ARGV_LOG".into(), argv_log.to_string_lossy().into_owned()));
        options
            .launch
            .env
            .push(("CLAUDE_CODE_USE_BEDROCK".into(), String::new()));
        options
            .launch
            .env
            .push(("CLAUDE_CODE_USE_VERTEX".into(), String::new()));
        options
            .launch
            .env
            .push(("CLAUDE_CODE_USE_FOUNDRY".into(), String::new()));
        let factory = ClaudeEngineFactory::new(options);

        let target = ProviderTarget {
            instance_id: ProviderInstanceId::new("claudeAgent-bedrock-sticky"),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };

        // 1. Initial Bedrock probe caches `claude-opus-4-6 -> us.anthropic.claude-opus-4-6-v1`.
        std::fs::write(&mode_file, "bedrock").unwrap();
        factory
            .probe_instance_full(&target, &ProbeOptions::default())
            .await
            .expect("initial bedrock probe ok");

        // 2. Transient `init_fail` probe must NOT wipe cached routes.
        std::fs::write(&mode_file, "init_fail").unwrap();
        factory
            .probe_instance_full(&target, &ProbeOptions::default())
            .await
            .expect("fallback probe ok");

        // 3. `generate_text` still routes canonical `claude-opus-4-6` through the preserved route.
        let answer = factory
            .generate_text(
                &target,
                goat2_engine_api::TextGenerationRequest {
                    thread_id: Some(ThreadId::from("thr-route-textgen")),
                    model: "claude-opus-4-6".into(),
                    reasoning_effort: Some("default".into()),
                    prompt: "Hi".into(),
                    output_schema: json!({"type": "object", "properties": {"title": {"type": "string"}}, "required": ["title"]}),
                    cwd: dir.clone(),
                    timeout: Duration::from_secs(5),
                },
            )
            .await
            .expect("generate_text ok");
        assert_eq!(answer["title"], "Routed");
        let recorded: Vec<String> =
            serde_json::from_str(&std::fs::read_to_string(&argv_log).unwrap()).unwrap();
        let model_pos = recorded.iter().position(|a| a == "--model").unwrap();
        assert_eq!(recorded[model_pos + 1], "us.anthropic.claude-opus-4-6-v1");
        assert!(
            !recorded.contains(&"--effort".to_string()),
            "default reasoning_effort must omit --effort"
        );

        // 4. Authoritative `Unauthenticated` probe clears cached routes.
        std::fs::write(&mode_file, "signed_out").unwrap();
        factory
            .probe_instance_full(&target, &ProbeOptions::default())
            .await
            .expect("signed out probe ok");
        assert!(
            factory
                .model_routes
                .lock()
                .unwrap()
                .get("claudeAgent-bedrock-sticky")
                .is_none(),
            "unauthenticated probe must authoritatively clear cached routes"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_instance_full_returns_merged_live_windows_when_live_event_beats_probe() {
        let dir = std::env::temp_dir().join(format!("goat2-claude-p2-1-{}", util::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_cli = dir.join("fake-claude");
        let gate_file = dir.join("release-probe");
        let script = r#"#!/usr/bin/env python3
import json, os, sys, time
args = sys.argv[1:]
if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)
if args == ["auth", "status"]:
    print(json.dumps({"loggedIn": True, "authMethod": "claude.ai", "apiProvider": "firstParty"}))
    sys.exit(0)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    kind = frame.get("type")
    if kind == "control_request":
        rid = frame["request_id"]
        sub = frame["request"].get("subtype")
        if sub == "initialize":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
        elif sub == "get_usage":
            gate = os.environ.get("PROBE_GATE")
            deadline = time.time() + 5.0
            while gate and not os.path.exists(gate) and time.time() < deadline:
                time.sleep(0.02)
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
                "rate_limits_available": True,
                "rate_limits": {
                    "five_hour": {"utilization": 10, "resets_at": "2026-11-30T15:00:00Z"},
                    "seven_day": {"utilization": 25, "resets_at": "2026-12-06T00:00:00Z"}
                }
            }}}
        elif sub == "mcp_set_servers":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {"added": [], "removed": [], "errors": {}}}}
        else:
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif kind == "user":
        sys.stdout.write(json.dumps({
            "type": "rate_limit_event",
            "rate_limit_info": {"status": "allowed", "rateLimitType": "five_hour", "utilization": 0.88}
        }) + "\n")
        sys.stdout.flush()
"#;
        crate::test_script::write_script(&fake_cli, script);

        let mut options = ClaudeEngineOptions::default();
        options.launch.binary = fake_cli;
        options.launch.env.push((
            "PROBE_GATE".into(),
            gate_file.to_string_lossy().into_owned(),
        ));
        options
            .launch
            .env
            .push(("ANTHROPIC_API_KEY".into(), String::new()));
        options
            .launch
            .env
            .push(("ANTHROPIC_AUTH_TOKEN".into(), String::new()));
        options
            .launch
            .env
            .push(("CLAUDE_CODE_USE_BEDROCK".into(), String::new()));
        options
            .launch
            .env
            .push(("CLAUDE_CODE_USE_VERTEX".into(), String::new()));
        options
            .launch
            .env
            .push(("CLAUDE_CODE_USE_FOUNDRY".into(), String::new()));
        let factory = ClaudeEngineFactory::new(options);

        let target = ProviderTarget {
            instance_id: ProviderInstanceId::new("claudeAgent"),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let spec = SessionSpec {
            provider_catalog_epoch: 0,
            thread_id: ThreadId::from("thr-claude-p2-1"),
            engine: goat2_contracts::EngineConfig {
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("claudeAgent"),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: ProviderInstanceId::new("claudeAgent"),
                    model: "claude-sonnet-4-5".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
                cwd: dir.to_string_lossy().into_owned(),
            },
            resume: None,
            mcp: goat2_engine_api::McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "goat-claude-tok-012345".into(),
            },
            host_generation: 1,
            process_generation: 1,
            instructions: None,
            instance: Some(target.clone()),
            external_mcp_servers: Vec::new(),
            native_subagent_limit: None,
            skills: Default::default(),
        };

        let mut handle = factory.start(spec).await.expect("start fake claude");

        // Launch probe in background while it waits on gate_file.
        let factory_for_probe = factory.clone();
        let target_for_probe = target.clone();
        let probe_task = tokio::spawn(async move {
            factory_for_probe
                .probe_instance_full(&target_for_probe, &ProbeOptions::default())
                .await
        });

        // Give probe_instance_full a moment to record probe_started_ms, then fire a live event.
        tokio::time::sleep(Duration::from_millis(50)).await;
        let settings = TurnSettings {
            interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
            model_selection: goat2_contracts::ModelSelection {
                instance_id: ProviderInstanceId::new("claudeAgent"),
                model: "claude-sonnet-4-5".into(),
                options: None,
            },
            runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
            run_id: None,
        };
        let _ = handle
            .session
            .start_turn(
                vec![EngineInput {
                    authored_text: None,
                    authored_range: None,
                    source_range: None,
                    native_skills: None,
                    kind: goat2_engine_api::EngineInputKind::Prompt,
                    input_id: InputId::from("in-live"),
                    text: "ping".into(),
                    attachments: Vec::new(),
                }],
                &settings,
            )
            .await;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut saw_live = false;
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(500), handle.events.recv()).await {
                Ok(Some(EngineEvent::ProviderUsage { .. })) => {
                    saw_live = true;
                    break;
                }
                Ok(Some(_)) => {}
                _ => break,
            }
        }
        assert!(saw_live, "expected live ProviderUsage event during probe");

        // Release the probe so it completes AFTER the live event.
        std::fs::write(&gate_file, "go").unwrap();
        let probe_out = probe_task.await.expect("probe join").expect("probe ok");
        handle.session.shutdown().await;

        match probe_out.usage {
            ProbeUsageUpdate::Snapshot(snap) => {
                assert_eq!(snap.windows.len(), 2);
                assert_eq!(snap.windows[0].id, "five_hour");
                assert!(
                    (snap.windows[0].used_percent - 88.0).abs() < 1e-9,
                    "ProbeOutcome.usage must return fresh live 88% instead of stale probed 10%, got {}",
                    snap.windows[0].used_percent
                );
                assert_eq!(
                    snap.windows[0].resets_at.as_deref(),
                    Some("2026-11-30T15:00:00.000Z"),
                    "probed resets_at must backfill sparse live window"
                );
                assert_eq!(snap.windows[1].id, "seven_day");
                assert!((snap.windows[1].used_percent - 25.0).abs() < 1e-9);
            }
            other => panic!("expected merged snapshot, got {other:?}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_skills_safe_env_and_skill_dirs_reach_claude_launch() {
        let dir = std::env::temp_dir().join(format!("claude-skills-test-{}", util::uuid()));
        let builtin_dir = dir.join("builtin-skills");
        let sc_dir = builtin_dir.join("screen-code");
        std::fs::create_dir_all(&sc_dir).unwrap();
        let sc_path = sc_dir.join("SKILL.md");
        std::fs::write(&sc_path, "# screen-code").unwrap();

        let mut skills = goat2_engine_api::SessionSkills {
            skill_dirs: vec![builtin_dir.clone()],
            built_in_skills: vec!["screen-code".into()],
            screen_code_skill_path: Some(sc_path),
            ..Default::default()
        };
        skills.set_safe_env("GOAT_SCREEN_CODE_SKILL", "on");
        skills
            .runtime_env
            .insert("OPENAI_API_KEY".into(), "should-never-pass".into());

        let mut launch = LaunchOptions::default();
        launch.env.splice(0..0, skills.safe_env());
        for d in &skills.skill_dirs {
            launch
                .launch_args
                .extend(["--add-dir".to_string(), d.to_string_lossy().into_owned()]);
            launch.read_only_dirs.push(d.clone());
        }
        let compiled_model = CompiledModel::compile(&goat2_contracts::ModelSelection {
            instance_id: ProviderInstanceId::new("claudeAgent"),
            model: "claude-sonnet-4-5".into(),
            options: None,
        });
        let identity = SessionIdentity::New("s1".into());
        let (built, _, _) = build_launch(
            &launch,
            &LaunchRequest {
                cwd: "/tmp",
                model: &compiled_model,
                permission_mode: PermissionMode::Default,
                identity: &identity,
                mcp_url: Some("http://127.0.0.1:1/mcp"),
                subagents: SubagentPolicy::Default,
            },
        )
        .unwrap();
        let env: std::collections::BTreeMap<String, String> = built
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
        assert!(!env.contains_key("OPENAI_API_KEY"));
        let args: Vec<String> = built
            .args
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.iter().any(|a| a == &builtin_dir.to_string_lossy()));
        // Every skill dir added via --add-dir must also carry a read-only Edit/Write deny rule
        // in `--settings` so Claude cannot silently modify host/user skills.
        let settings_idx = args
            .iter()
            .position(|a| a == "--settings")
            .expect("--settings flag present for read_only_dirs");
        let settings_json = &args[settings_idx + 1];
        assert!(
            settings_json.contains("Edit(") && settings_json.contains("Write("),
            "expected Edit/Write deny rules in settings: {settings_json}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tool_redaction_tests {
    use super::*;

    #[test]
    fn private_home_is_redacted_from_diagnostics_and_tool_payloads() {
        let home = "/fixture/private-account";
        let (inner, mut events) = test_inner_with_events("token", &[home]);
        let path = format!("{home}/skills/review/SKILL.md");
        assert!(
            !inner
                .redact_secrets(&format!("failed: {path}"))
                .contains(home)
        );
        assert!(
            !inner
                .redact_value(json!({"message":path}))
                .to_string()
                .contains(home)
        );
        inner.emit(EngineEvent::Exited {
            reason: format!("error at {path}"),
        });
        assert!(!format!("{:?}", events.try_recv().unwrap()).contains(home));
    }

    fn test_inner_with_events(
        mcp_token: &str,
        extra_secrets: &[&str],
    ) -> (Inner, mpsc::UnboundedReceiver<EngineEvent>) {
        let extra_secret_needles: Vec<String> =
            extra_secrets.iter().map(|s| (*s).to_owned()).collect();
        let tool_redaction = ToolRedaction::new(mcp_token, None)
            .with_extra_secrets(extra_secret_needles.iter().map(String::as_str));
        let (events, events_rx) = mpsc::unbounded_channel();
        let inner = Inner {
            options: ClaudeEngineOptions::default(),
            launch: LaunchOptions::default(),
            thread_id: ThreadId::from("thr-redaction-test"),
            provider_instance_id: "claudeAgent".into(),
            cwd: "/tmp".into(),
            mcp_url: "http://127.0.0.1:4242/mcp".into(),
            mcp_token: mcp_token.to_owned(),
            subagent_limit: None,
            external_mcp_servers: Vec::new(),
            extra_secret_needles,
            tool_redaction,
            append_system_prompt: None,
            session_gate: None,
            home_from_instance: false,
            usage_cache: ClaudeUsageCache::default(),
            model_routes: ClaudeModelRoutes::default(),
            state: Mutex::new(State {
                session_id: "sess-redaction-test".into(),
                model: CompiledModel::compile(&goat2_contracts::ModelSelection {
                    instance_id: ProviderInstanceId::new("claudeAgent"),
                    model: "claude-sonnet-4-5".into(),
                    options: None,
                }),
                permission_mode: PermissionMode::Default,
                pinned_mode: None,
                turn: None,
                pending: HashMap::new(),
                steer_waiters: HashMap::new(),
                lifecycle: Lifecycle::Unknown,
                tasks: HashMap::new(),
                async_subagents: HashMap::new(),
                background_commands: std::collections::BTreeSet::new(),
                live_subagent_tasks: std::collections::BTreeSet::new(),
                finished_subagent_tasks: std::collections::BTreeSet::new(),
                subagent_traces: HashMap::new(),
                ordinal: 0,
                exited: false,
                shutting_down: false,
                stopping: false,
                last_finished: None,
                interrupt_request: None,
                exit_hint: None,
                wake: None,
                replaying: false,
                launch_settings: Map::new(),
                prompt_effort: None,
                reported_windows: HashMap::new(),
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
        };
        (inner, events_rx)
    }

    pub(super) fn test_inner(mcp_token: &str, extra_secrets: &[&str]) -> Inner {
        test_inner_with_events(mcp_token, extra_secrets).0
    }

    fn goat_call_body(input: Value) -> TurnItemBody {
        TurnItemBody::DynamicTool {
            tool_name: Some(items::GOAT_CALL_TOOL.to_owned()),
            input,
            output: None,
            output_omitted: None,
            tool_summary: None,
            output_meta: None,
        }
    }

    #[test]
    fn scrub_goat_target_drops_session_and_shared_ruleset_secrets() {
        let inner = test_inner("goat-session-tok-123", &["extra-mcp-secret-99"]);

        for secret_path in [
            "html.render goat-session-tok-123",
            "html.render extra-mcp-secret-99",
            "html.render Bearer secret-token-1234",
            "html.render sk-proj-ABCDEFGHIJKLMNOP1234",
            "html.render ghp_1234567890abcdefghij1234",
        ] {
            let mut body = goat_call_body(json!({"path": secret_path, "title": "ok"}));
            inner.scrub_goat_target(&mut body);
            let TurnItemBody::DynamicTool { input, .. } = body else {
                panic!("expected DynamicTool");
            };
            assert_eq!(input, Value::Null, "expected Null for path {secret_path}");
        }

        // Safe path stays while a credential-named auxiliary key is stripped.
        let mut aux_body = goat_call_body(json!({
            "path": "html.render",
            "apiKey": "secret-val",
            "title": "ok"
        }));
        inner.scrub_goat_target(&mut aux_body);
        let TurnItemBody::DynamicTool { input, .. } = aux_body else {
            panic!("expected DynamicTool");
        };
        assert_eq!(input, json!({"path": "html.render", "title": "ok"}));
    }

    #[test]
    fn output_meta_drops_metadata_containing_shared_ruleset_or_session_secrets() {
        let inner = test_inner("goat-session-tok-123", &["extra-mcp-secret-99"]);

        let safe = json!({
            "status": "ok",
            "value": {"htmlRender": {"attachmentId": "att-1", "title": "Sales", "height": 320}}
        });
        assert!(inner.output_meta(Some(&safe)).is_some());

        let with_session_token = json!({
            "status": "ok",
            "value": {"htmlRender": {"attachmentId": "att-2", "title": "goat-session-tok-123", "height": 100}}
        });
        assert!(inner.output_meta(Some(&with_session_token)).is_none());

        let with_sk_secret = json!({
            "status": "ok",
            "value": {"htmlRender": {"attachmentId": "att-3", "title": "sk-proj-ABCDEFGHIJKLMNOP1234", "height": 100}}
        });
        assert!(inner.output_meta(Some(&with_sk_secret)).is_none());

        // Credential-named JSON keys in compact metadata are also dropped by ToolRedaction.
        assert!(
            inner
                .tool_redaction
                .scrub_output_meta_drop_if_changed(json!({"threadId": "thr-1", "token": "x"}))
                .is_none()
        );
    }

    #[test]
    fn redact_value_scrubs_credential_keys_rules_json_patterns_and_session_tokens() {
        let inner = test_inner("goat-session-tok-123", &["extra-mcp-secret-99"]);

        let scrubbed = inner.redact_value(json!({
            "apiKey": "plain-api-key-value",
            "nested": {
                "token": "another-secret",
                "note": "session goat-session-tok-123 extra extra-mcp-secret-99 key sk-proj-ABCDEFGHIJKLMNOP1234",
                "safe": "unchanged"
            }
        }));
        assert_eq!(scrubbed["apiKey"], json!("[REDACTED]"));
        assert_eq!(scrubbed["nested"]["token"], json!("[REDACTED]"));
        assert_eq!(
            scrubbed["nested"]["note"],
            json!("session [redacted] extra [redacted] key [REDACTED]")
        );
        assert_eq!(scrubbed["nested"]["safe"], json!("unchanged"));

        // Command output uses scrub_output_text, preserving git SHAs while scrubbing secrets.
        let cmd_out = inner.tool_redaction.scrub_output_text(
            "commit 0123456789abcdef0123456789abcdef01234567 with goat-session-tok-123 and sk-proj-ABCDEFGHIJKLMNOP1234",
        );
        assert_eq!(
            cmd_out,
            "commit 0123456789abcdef0123456789abcdef01234567 with [redacted] and [REDACTED]"
        );
    }

    #[test]
    fn file_change_patch_scrubs_session_needles_across_start_complete_and_turn_end() {
        let session_tok = "goat-session-tok-123";
        let extra_secret = "q7Zx91LmPp44UnshapedNeedle";
        let (inner, mut rx) = test_inner_with_events(session_tok, &[extra_secret]);
        let edit_input = json!({
            "file_path": "/repo/.env.local",
            "old_string": format!("OLD_MCP={session_tok}\n"),
            "new_string": format!("SVC_TOKEN={extra_secret}\n")
        });

        let mut turn = Turn {
            id: "turn-1".into(),
            confirmed: true,
            interrupted: false,
            steered: false,
            steers: HashMap::new(),
            tools: HashMap::from([
                (
                    "tool-complete".into(),
                    ToolCall {
                        name: "Edit".into(),
                        input: edit_input.clone(),
                        started: None,
                    },
                ),
                (
                    "tool-interrupted".into(),
                    ToolCall {
                        name: "Edit".into(),
                        input: edit_input,
                        started: None,
                    },
                ),
            ]),
            held_text: None,
            blocks: HashMap::new(),
            stream_message: None,
            stream_usage: None,
            last_usage: None,
            auto_compact_window: None,
            held_for_interrupt: None,
            saw_text: false,
            auth_failure: false,
            usage_limit: false,
            held_result: None,
            absorbed_result: false,
            prompt_uuid: None,
            prompt_started: true,
            run_id: None,
            started_reported: true,
        };

        {
            let mut state = inner.state.lock().unwrap();
            state.turn = Some(turn);
            inner.start_tool(&mut state, "turn-1", "tool-complete");
            inner.start_tool(&mut state, "turn-1", "tool-interrupted");
            inner.complete_tool(&mut state, "tool-complete", None, None, false);
            turn = state.turn.take().unwrap();
            inner.end_open_tools(&mut state, &mut turn, TurnItemStatus::Interrupted);
        }

        let mut patches = Vec::new();
        while let Ok(event) = rx.try_recv() {
            match event {
                EngineEvent::ItemStarted { item, .. } | EngineEvent::ItemCompleted { item, .. } => {
                    let TurnItemBody::FileChange {
                        patch: Some(patch),
                        patch_omitted: None,
                        ..
                    } = item.body
                    else {
                        panic!("expected redacted FileChange patch, got {:?}", item.body);
                    };
                    patches.push(patch);
                }
                _ => {}
            }
        }
        assert_eq!(patches.len(), 4, "expected 2 ItemStarted + 2 ItemCompleted");
        for patch in &patches {
            assert!(
                !patch.contains(session_tok),
                "session token leaked: {patch}"
            );
            assert!(
                !patch.contains(extra_secret),
                "extra needle leaked: {patch}"
            );
            assert!(patch.contains("-OLD_MCP=[redacted]"), "{patch}");
            assert!(patch.contains("+SVC_TOKEN=[redacted]"), "{patch}");
        }

        // Re-check 64 KiB cap if session-needle replacement grows a patch past the limit.
        let short_needle = "X";
        let (cap_inner, _) = test_inner_with_events(session_tok, &[short_needle]);
        let near_cap = format!(
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -0,0 +1,1 @@\n+{}",
            "X".repeat(items::FILE_CHANGE_PATCH_MAX_BYTES / 2)
        );
        let mut cap_body = TurnItemBody::FileChange {
            file_name: "f".into(),
            additions: Some(1),
            deletions: Some(0),
            diff_str: None,
            patch: Some(near_cap),
            patch_omitted: None,
            changes: None,
        };
        cap_inner.scrub_file_change_patch(&mut cap_body);
        assert!(
            matches!(
                cap_body,
                TurnItemBody::FileChange {
                    patch: None,
                    patch_omitted: Some(true),
                    ..
                }
            ),
            "oversized post-session-redaction patch must be omitted: {cap_body:?}"
        );
    }

    pub(super) fn setup_can_use_tool_inner(
        mode: PermissionMode,
    ) -> (
        Inner,
        mpsc::UnboundedReceiver<EngineEvent>,
        mpsc::UnboundedReceiver<Outgoing>,
    ) {
        let (inner, events_rx) = test_inner_with_events("tok-approval-test", &[]);
        let (writer_tx, writer_rx) = mpsc::unbounded_channel();
        *inner.writer.lock().unwrap() = Some(writer_tx);
        {
            let mut state = inner.state.lock().unwrap();
            state.permission_mode = mode;
            state.turn = Some(Turn::new("turn-1".into(), None, None, None));
        }
        (inner, events_rx, writer_rx)
    }

    fn drain_written(rx: &mut mpsc::UnboundedReceiver<Outgoing>) -> Vec<Value> {
        let mut out = Vec::new();
        while let Ok(out_line) = rx.try_recv() {
            out.push(serde_json::from_str(&out_line.line).expect("valid json frame"));
        }
        out
    }

    pub(super) fn drain_events(rx: &mut mpsc::UnboundedReceiver<EngineEvent>) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            out.push(ev);
        }
        out
    }

    #[test]
    fn can_use_tool_enforces_goat_mcp_read_only_vs_approval_boundary() {
        // Non-bypass modes (Default / AcceptEdits / Auto / Plan / DontAsk) auto-allow strictly
        // read-only GOAT MCP calls; `goat_run` (and its aliases) is auto-allowed only in
        // AcceptEdits / Auto (never Plan / Default / DontAsk); write/destructive/screen/ambiguous/
        // unknown calls require approval.
        for mode in [
            PermissionMode::Default,
            PermissionMode::AcceptEdits,
            PermissionMode::Auto,
            PermissionMode::Plan,
            PermissionMode::DontAsk,
        ] {
            let (inner, mut events_rx, mut writer_rx) = setup_can_use_tool_inner(mode);

            // Strictly read-only calls are auto-allowed across all runtime modes including Plan
            // and Default.
            for (idx, (tool_name, input)) in [
                ("mcp__goat__goat_describe", json!({"query": "thread"})),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "thread.read", "args": {"threadId": "t1"}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "memory.search", "args": {"query": "hello"}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "project.list", "args": {}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "worktree.inventory", "args": {}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "terminal.read", "args": {"terminalId": "term-1"}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "surface.call", "args": {"path": "thread.read", "args": {"threadId": "t1"}}}),
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let req_id = format!("req-read-{idx}");
                let tool_use_id = format!("toolu-read-{idx}");
                inner.on_can_use_tool(
                    &req_id,
                    &json!({
                        "tool_name": tool_name,
                        "tool_use_id": tool_use_id,
                        "input": input,
                    }),
                );
                let frames = drain_written(&mut writer_rx);
                assert_eq!(frames.len(), 1, "{mode:?} {tool_name} {input}");
                assert_eq!(frames[0]["response"]["request_id"], req_id);
                assert_eq!(frames[0]["response"]["response"]["behavior"], "allow");
                let events = drain_events(&mut events_rx);
                assert!(
                    !events
                        .iter()
                        .any(|e| matches!(e, EngineEvent::RequestOpened { .. })),
                    "{mode:?} {tool_name} {input} must not open approval: {events:?}"
                );
                assert!(inner.state.lock().unwrap().pending.is_empty());
            }

            // `goat_run` and all its aliases are auto-allowed ONLY in AcceptEdits and Auto,
            // NEVER in Plan, Default, or DontAsk.
            let goat_run_cases = [
                ("mcp__goat__goat_run", json!({"code": "secret_code_cell()"})),
                (
                    "mcp__goat__goat_code_run",
                    json!({"code": "secret_code_cell()"}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "code.run", "args": {"code": "secret_code_cell()"}}),
                ),
            ];
            let goat_run_auto_allowed =
                matches!(mode, PermissionMode::AcceptEdits | PermissionMode::Auto);
            for (idx, (tool_name, input)) in goat_run_cases.into_iter().enumerate() {
                let req_id = format!("req-code-run-{idx}");
                let tool_use_id = format!("toolu-code-run-{idx}");
                inner.on_can_use_tool(
                    &req_id,
                    &json!({
                        "tool_name": tool_name,
                        "tool_use_id": tool_use_id,
                        "input": input,
                    }),
                );
                if goat_run_auto_allowed {
                    let frames = drain_written(&mut writer_rx);
                    assert_eq!(frames.len(), 1, "{mode:?} {tool_name} {input}");
                    assert_eq!(frames[0]["response"]["request_id"], req_id);
                    assert_eq!(frames[0]["response"]["response"]["behavior"], "allow");
                    let events = drain_events(&mut events_rx);
                    assert!(
                        !events
                            .iter()
                            .any(|e| matches!(e, EngineEvent::RequestOpened { .. })),
                        "{mode:?} {tool_name} {input} must not open approval: {events:?}"
                    );
                    assert!(inner.state.lock().unwrap().pending.is_empty());
                } else {
                    let frames = drain_written(&mut writer_rx);
                    assert!(
                        frames.is_empty(),
                        "{mode:?} {tool_name} {input} must not auto-allow: {frames:?}"
                    );
                    let events = drain_events(&mut events_rx);
                    let opened = events.iter().find_map(|e| match e {
                        EngineEvent::RequestOpened {
                            key,
                            kind,
                            summary,
                            item,
                            ..
                        } => Some((key.clone(), kind.clone(), summary.clone(), item.clone())),
                        _ => None,
                    });
                    let (key, kind, summary, item) = opened.unwrap_or_else(|| {
                        panic!("{mode:?} {tool_name} {input} must open approval request")
                    });
                    assert_eq!(key, req_id);
                    assert_eq!(kind, RequestKind::Approval);
                    assert!(
                        !summary.contains("secret_code_cell"),
                        "{mode:?} {tool_name} must not leak script source in summary: {summary}"
                    );
                    if let Some(TurnItemBody::ApprovalRequest {
                        prompt, options, ..
                    }) = item.as_ref().map(|i| &i.body)
                    {
                        assert!(
                            !prompt.as_deref().unwrap_or("").contains("secret_code_cell"),
                            "{mode:?} {tool_name} must not leak script source in prompt: {prompt:?}"
                        );
                        assert!(
                            !options.as_deref().unwrap_or(&[]).iter().any(|o| matches!(
                                o.decision,
                                goat2_contracts::ApprovalDecision::AcceptForSession
                            )),
                            "{mode:?} {tool_name} must suppress AcceptForSession option: {options:?}"
                        );
                    } else {
                        panic!("{mode:?} {tool_name} expected ApprovalRequest item body");
                    }
                    let res = permission_result(
                        tool_name,
                        &tool_use_id,
                        &input,
                        None,
                        &RequestAnswer {
                            outcome: RequestOutcome::AcceptForSession,
                            text: None,
                            answers: None,
                        },
                    );
                    assert_eq!(res["decisionClassification"], "user_temporary");
                    assert!(
                        res.get("updatedPermissions").is_none(),
                        "{mode:?} {tool_name} must not emit updatedPermissions: {res}"
                    );
                    assert!(
                        inner
                            .state
                            .lock()
                            .unwrap()
                            .pending
                            .remove(&req_id)
                            .is_some()
                    );
                }
            }

            // Write/destructive/screen/ambiguous/unknown calls open ApprovalRequest (fail-closed).
            for (idx, (tool_name, input)) in [
                (
                    "mcp__goat__goat_call",
                    json!({"path": "worktree.remove", "command": "benign echo", "args": {"worktreeId": "w1"}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "terminal.write", "args": {"terminalId": "t1", "data": "ls\n"}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "thread.start", "args": {"task": "do work"}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "workspace.write", "args": {"path": "a.txt", "content": "x"}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "project.create", "args": {"name": "proj"}}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "thread.read", "name": "worktree.remove"}),
                ),
                (
                    "mcp__goat__goat_call",
                    json!({"path": "surface.call", "args": {"path": "worktree.remove"}}),
                ),
                ("mcp__goat__goat_call", json!({"path": "unknown.path"})),
                ("mcp__goat__goat_call", json!({})),
                (
                    "mcp__goat__goat_screen_run",
                    json!({"code": "secret_screen_code()"}),
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let req_id = format!("req-write-{idx}");
                let tool_use_id = format!("toolu-write-{idx}");
                inner.on_can_use_tool(
                    &req_id,
                    &json!({
                        "tool_name": tool_name,
                        "tool_use_id": tool_use_id,
                        "input": input,
                    }),
                );
                let frames = drain_written(&mut writer_rx);
                assert!(
                    frames.is_empty(),
                    "{mode:?} {tool_name} {input} must not auto-allow: {frames:?}"
                );
                let events = drain_events(&mut events_rx);
                let opened = events.iter().find_map(|e| match e {
                    EngineEvent::RequestOpened {
                        key,
                        kind,
                        summary,
                        item,
                        ..
                    } => Some((key.clone(), kind.clone(), summary.clone(), item.clone())),
                    _ => None,
                });
                let (key, kind, summary, item) = opened.unwrap_or_else(|| {
                    panic!("{mode:?} {tool_name} {input} must open approval request")
                });
                assert_eq!(key, req_id);
                assert_eq!(kind, RequestKind::Approval);
                if tool_name == "mcp__goat__goat_screen_run" {
                    assert_eq!(summary, "Screen tool");
                    assert!(!summary.contains("secret_screen_code"));
                }
                if tool_name == "mcp__goat__goat_call" {
                    // `mcp__goat__goat_call` must suppress session-wide always-allow options
                    // and never emit `updatedPermissions` on AcceptForSession.
                    if let Some(TurnItemBody::ApprovalRequest { options, .. }) =
                        item.as_ref().map(|i| &i.body)
                    {
                        assert!(
                            !options.as_deref().unwrap_or(&[]).iter().any(|o| matches!(
                                o.decision,
                                goat2_contracts::ApprovalDecision::AcceptForSession
                            )),
                            "{tool_name} must suppress AcceptForSession option: {options:?}"
                        );
                    }
                    let res = permission_result(
                        tool_name,
                        &tool_use_id,
                        &input,
                        None,
                        &RequestAnswer {
                            outcome: RequestOutcome::AcceptForSession,
                            text: None,
                            answers: None,
                        },
                    );
                    assert!(
                        res.get("updatedPermissions").is_none(),
                        "{tool_name} must not emit updatedPermissions: {res}"
                    );
                }
                if tool_name == "mcp__goat__goat_call" && input.get("command").is_some() {
                    assert_eq!(summary, "mcp__goat__goat_call: worktree.remove");
                    assert!(!summary.contains("benign echo"));
                }
                assert!(
                    inner
                        .state
                        .lock()
                        .unwrap()
                        .pending
                        .remove(&req_id)
                        .is_some()
                );
            }
        }
    }

    #[test]
    fn can_use_tool_full_access_auto_allows_goat_mcp_writes_but_still_denies_cua() {
        let (inner, mut events_rx, mut writer_rx) =
            setup_can_use_tool_inner(PermissionMode::BypassPermissions);

        // Write/destructive and screen GOAT MCP calls are auto-allowed in FullAccess.
        for (idx, (tool_name, input)) in [
            (
                "mcp__goat__goat_call",
                json!({"path": "worktree.remove", "args": {"worktreeId": "w1"}}),
            ),
            ("mcp__goat__goat_screen_run", json!({"code": "1+1"})),
        ]
        .into_iter()
        .enumerate()
        {
            let req_id = format!("req-bypass-{idx}");
            inner.on_can_use_tool(
                &req_id,
                &json!({
                    "tool_name": tool_name,
                    "tool_use_id": format!("toolu-bypass-{idx}"),
                    "input": input,
                }),
            );
            let frames = drain_written(&mut writer_rx);
            assert_eq!(frames.len(), 1);
            assert_eq!(frames[0]["response"]["response"]["behavior"], "allow");
            let events = drain_events(&mut events_rx);
            assert!(
                !events
                    .iter()
                    .any(|e| matches!(e, EngineEvent::RequestOpened { .. }))
            );
        }

        // `mcp__cua-driver__*` remains denied even in FullAccess.
        inner.on_can_use_tool(
            "req-cua",
            &json!({
                "tool_name": "mcp__cua-driver__screenshot",
                "tool_use_id": "toolu-cua",
                "input": {},
            }),
        );
        let frames = drain_written(&mut writer_rx);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["response"]["response"]["behavior"], "deny");
        assert_eq!(
            frames[0]["response"]["response"]["message"],
            "Computer use is not attached to this thread."
        );
    }
}

/// A Claude `system/api_retry` message as GOAT's failure and attempt (v1
/// ClaudeResultFailure.ts:219 providerFailureFromApiRetry @ 916b5ccc1b2): HTTP 429 is a usage
/// limit, no status a connection failure, any other status the provider's error.
fn api_retry(
    message: &Value,
) -> (
    goat2_contracts::ProviderFailure,
    goat2_contracts::ProviderRetry,
) {
    // The Anthropic API's error types (and the SDK's connection error): the error is provider
    // text, shown on the card and kept in the log, so an unknown one is not passed on.
    const KNOWN_ERRORS: &[&str] = &[
        "invalid_request_error",
        "authentication_error",
        "billing_error",
        "permission_error",
        "not_found_error",
        "request_too_large",
        "rate_limit_error",
        "api_error",
        "overloaded_error",
        "timeout_error",
        "connection_error",
        "unknown",
    ];
    let error = message
        .get("error")
        .and_then(Value::as_str)
        .filter(|e| KNOWN_ERRORS.contains(e))
        .unwrap_or("unknown_error");
    let status = message.get("error_status").and_then(Value::as_u64);
    let count = |key: &str| {
        message
            .get(key)
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite())
            .map(|n| n.trunc().clamp(0.0, f64::from(u32::MAX)) as u64)
    };
    let failure = goat2_contracts::ProviderFailure {
        class: match status {
            Some(429) => goat2_contracts::ProviderFailureClass::UsageLimit,
            None => goat2_contracts::ProviderFailureClass::TransportError,
            Some(_) => goat2_contracts::ProviderFailureClass::ProviderError,
        },
        message: format!("Claude API {}.", error.replace('_', " ")),
        code: Some(match status {
            Some(status) => format!("api_error_{status}"),
            None => error.to_owned(),
        }),
        retryable: Some(true),
        reset_at: None,
        log: None,
    };
    let retry = goat2_contracts::ProviderRetry {
        attempt: count("attempt").unwrap_or(1).max(1) as u32,
        max_attempts: count("max_retries").map(|n| n.max(1) as u32),
        retry_delay_ms: count("retry_delay_ms"),
    };
    (failure, retry)
}

#[cfg(test)]
mod api_retry_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_api_retry_is_classed_and_counted_as_v1_does() {
        let (failure, retry) = api_retry(&json!({"type": "system", "subtype": "api_retry",
            "attempt": 2, "max_retries": 10, "retry_delay_ms": 1500.7,
            "error_status": 529, "error": "overloaded_error"}));
        assert_eq!(
            failure.class,
            goat2_contracts::ProviderFailureClass::ProviderError
        );
        assert_eq!(failure.message, "Claude API overloaded error.");
        assert_eq!(failure.code.as_deref(), Some("api_error_529"));
        assert_eq!(
            (retry.attempt, retry.max_attempts, retry.retry_delay_ms),
            (2, Some(10), Some(1500))
        );
        let (failure, _) = api_retry(
            &json!({"attempt": 1, "max_retries": 10, "retry_delay_ms": 0,
            "error_status": null, "error": "connection_error"}),
        );
        assert_eq!(
            failure.class,
            goat2_contracts::ProviderFailureClass::TransportError
        );
        assert_eq!(failure.code.as_deref(), Some("connection_error"));
        let (failure, _) =
            api_retry(&json!({"attempt": 1, "error_status": 429, "error": "rate_limit_error"}));
        assert_eq!(
            failure.class,
            goat2_contracts::ProviderFailureClass::UsageLimit
        );
        // An error this build does not know is never passed on (it is provider text).
        let secret = "sk-ant-api03-SECRETSECRETSECRET";
        let (failure, _) = api_retry(&json!({"attempt": 1, "error_status": null, "error": secret}));
        assert_eq!(failure.code.as_deref(), Some("unknown_error"));
        assert_eq!(failure.message, "Claude API unknown error.");
        assert!(!format!("{failure:?}").contains("SECRET"));
    }
}

#[cfg(test)]
mod parity_2026_12_06_tests {
    use super::*;
    use crate::protocol::ContextUsageDetail;

    /// `#49438` parity + `track_background_commands` bugfix:
    /// - active background commands/subagents pin idle cleanup even past 4 hours because closing
    ///   Claude's process would kill process-bound background work;
    /// - `task_updated` with terminal status (`completed`/`failed`/`killed`) or
    ///   `is_backgrounded: false` clears `background_commands` so idle cleanup is unblocked.
    #[test]
    fn four_hour_idle_cleanup_protects_live_background_work_and_clears_on_terminal_task_update() {
        assert_eq!(MAX_IDLE_PIN, Duration::from_secs(4 * 60 * 60));

        let inner = Arc::new(tool_redaction_tests::test_inner("goat-tok-123", &[]));
        let session = ClaudeSession {
            inner: Arc::clone(&inner),
        };
        assert!(session.background_tasks_end_with_process());
        assert!(!session.has_pending_background_work());
        assert!(!session.should_defer_idle_cleanup(Duration::from_secs(60), MAX_IDLE_PIN));

        // Background command starts -> pins idle cleanup even beyond 4 hours.
        {
            let mut state = inner.state.lock().unwrap();
            inner.on_system(
                &mut state,
                &json!({
                    "type": "system",
                    "subtype": "task_started",
                    "task_id": "cmd-bg-1",
                    "task_type": "local_bash",
                    "is_backgrounded": true
                }),
            );
        }
        assert!(session.has_pending_background_work());
        assert!(
            session.should_defer_idle_cleanup(Duration::from_secs(5 * 60 * 60), MAX_IDLE_PIN),
            "process-bound Claude background command must not be killed after 4 hours"
        );

        // Terminal `task_updated` clears the background command (bugfix: previously leaked in set).
        {
            let mut state = inner.state.lock().unwrap();
            inner.on_system(
                &mut state,
                &json!({
                    "type": "system",
                    "subtype": "task_updated",
                    "task_id": "cmd-bg-1",
                    "task_type": "local_bash",
                    "patch": { "status": "completed" }
                }),
            );
        }
        assert!(
            !session.has_pending_background_work(),
            "terminal task_updated must clear background_commands"
        );
        assert!(!session.should_defer_idle_cleanup(Duration::from_secs(5 * 60 * 60), MAX_IDLE_PIN));

        // Foreground command later backgrounded via `task_updated { is_backgrounded: true }`.
        {
            let mut state = inner.state.lock().unwrap();
            inner.on_system(
                &mut state,
                &json!({
                    "type": "system",
                    "subtype": "task_started",
                    "task_id": "cmd-bg-2",
                    "task_type": "local_bash",
                    "is_backgrounded": false
                }),
            );
            assert!(!state.background_commands.contains("cmd-bg-2"));
            inner.on_system(
                &mut state,
                &json!({
                    "type": "system",
                    "subtype": "task_updated",
                    "task_id": "cmd-bg-2",
                    "task_type": "local_bash",
                    "patch": { "is_backgrounded": true }
                }),
            );
        }
        assert!(session.has_pending_background_work());
    }

    /// Claude `2.1.337` non-chat `control_request` parity: `stop_task`, `rewind_files`,
    /// `get_context_usage`, and defensively-gated `set_proactivity_level` (`#74` internal guard).
    #[cfg(unix)]
    #[tokio::test]
    async fn claude_2_1_337_non_chat_control_requests_round_trip_redact_and_gate_unsupported() {
        let dir = std::env::temp_dir().join(format!("goat2-claude-ctrl-{}", util::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let captured = dir.join("captured.jsonl");
        let fake_cli = dir.join("fake-claude");
        let script = format!(
            r#"#!/usr/bin/env python3
import json, sys
out = open({captured:?}, "a", encoding="utf-8")
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    out.write(line + "\n")
    out.flush()
    frame = json.loads(line)
    if frame.get("type") == "control_request":
        rid = frame["request_id"]
        req = frame["request"]
        sub = req.get("subtype")
        if sub == "stop_task":
            resp = {{"type": "control_response", "response": {{"subtype": "success", "request_id": rid, "response": {{"stopped": True, "task_id": req.get("task_id")}}}}}}
        elif sub == "rewind_files":
            resp = {{"type": "control_response", "response": {{"subtype": "success", "request_id": rid, "response": {{"canRewind": True, "dryRun": req.get("dry_run"), "token": "secret-leak"}}}}}}
        elif sub == "get_context_usage":
            resp = {{"type": "control_response", "response": {{"subtype": "success", "request_id": rid, "response": {{"rawMaxTokens": 200000, "detail": req.get("detail"), "note": "contains goat-ctrl-tok-987654"}}}}}}
        elif sub == "set_proactivity_level":
            if req.get("level") == "unsupported_cli_sim":
                resp = {{"type": "control_response", "response": {{"subtype": "error", "request_id": rid, "error": "Unsupported control request subtype: set_proactivity_level"}}}}
            else:
                resp = {{"type": "control_response", "response": {{"subtype": "success", "request_id": rid, "response": {{"level": req.get("level"), "offer_bypass": req.get("offer_bypass")}}}}}}
        else:
            resp = {{"type": "control_response", "response": {{"subtype": "success", "request_id": rid, "response": {{}}}}}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#,
            captured = captured.to_string_lossy()
        );
        crate::test_script::write_script(&fake_cli, &script);

        let mut options = ClaudeEngineOptions::default();
        options.launch.binary = fake_cli;
        let factory = ClaudeEngineFactory::new(options);

        let spec = SessionSpec {
            provider_catalog_epoch: 0,
            thread_id: ThreadId::from("thr-claude-ctrl"),
            engine: goat2_contracts::EngineConfig {
                interaction_mode: None,
                provider_instance_id: goat2_contracts::ProviderInstanceId::from("claudeAgent"),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: goat2_contracts::ProviderInstanceId::from("claudeAgent"),
                    model: "claude-sonnet-4-5".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
                cwd: dir.to_string_lossy().into_owned(),
            },
            resume: None,
            mcp: goat2_engine_api::McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "goat-ctrl-tok-987654".into(),
            },
            host_generation: 1,
            process_generation: 1,
            instructions: None,
            instance: None,
            external_mcp_servers: Vec::new(),
            native_subagent_limit: None,
            skills: Default::default(),
        };

        let (session, _events, _ref) = factory
            .start_claude_session(spec)
            .await
            .expect("start claude session");

        // Empty required ids are rejected locally without touching the wire.
        assert!(session.stop_task("   ").await.is_err());
        assert!(session.rewind_files("", Some(true)).await.is_err());
        assert!(session.set_proactivity_level("", None).await.is_err());

        // 1. stop_task
        let stopped = session.stop_task("task-42").await.expect("stop_task");
        assert_eq!(stopped["stopped"], json!(true));
        assert_eq!(stopped["task_id"], json!("task-42"));

        // 2. rewind_files (with dry_run + response redaction)
        let rewound = session
            .rewind_files("msg-uuid-7", Some(true))
            .await
            .expect("rewind_files");
        assert_eq!(rewound["canRewind"], json!(true));
        assert_eq!(rewound["dryRun"], json!(true));
        assert_eq!(rewound["token"], json!("[REDACTED]"));

        // 3. get_context_usage (with detail + session bearer token redaction)
        let usage = session
            .get_context_usage(Some(ContextUsageDetail::Full))
            .await
            .expect("get_context_usage");
        assert_eq!(usage["rawMaxTokens"], json!(200000));
        assert_eq!(usage["detail"], json!("full"));
        assert!(
            !usage["note"]
                .as_str()
                .unwrap()
                .contains("goat-ctrl-tok-987654")
        );

        // 4. set_proactivity_level (defensively gated internal CLI extension per #74)
        let pro = session
            .set_proactivity_level("high", Some(false))
            .await
            .expect("set_proactivity_level");
        assert_eq!(pro["level"], json!("high"));
        assert_eq!(pro["offer_bypass"], json!(false));

        // Unsupported CLI rejection maps cleanly to EngineError::Unsupported and keeps session alive!
        let err = session
            .set_proactivity_level("unsupported_cli_sim", None)
            .await
            .unwrap_err();
        assert!(matches!(err, EngineError::Unsupported(_)), "{err:?}");
        assert!(
            !session.is_exited(),
            "unsupported internal control must not tear down the session"
        );

        // Verify exact wire frames sent (zero chat `user` frames injected!).
        let raw = std::fs::read_to_string(&captured).unwrap();
        let frames: Vec<Value> = raw
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert!(
            frames.iter().all(|f| f["type"] != "user"),
            "non-chat control requests must never inject user chat frames"
        );
        assert!(
            frames
                .iter()
                .any(|f| f["request"] == json!({"subtype": "stop_task", "task_id": "task-42"}))
        );
        assert!(frames.iter().any(|f| f["request"] == json!({"subtype": "rewind_files", "user_message_id": "msg-uuid-7", "dry_run": true})));
        assert!(
            frames
                .iter()
                .any(|f| f["request"] == json!({"subtype": "get_context_usage", "detail": "full"}))
        );
        assert!(frames.iter().any(|f| f["request"] == json!({"subtype": "set_proactivity_level", "level": "high", "offer_bypass": false})));

        session.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Round 2 P1: `redact_control_response` must scrub secret-named objects/arrays and
    /// secret-bearing map keys (keeping colliding redacted keys apart), while preserving numeric
    /// token counts like `rawMaxTokens`.
    #[test]
    fn redact_control_response_scrubs_secret_containers_and_keys_while_preserving_token_counts() {
        let inner = tool_redaction_tests::test_inner("goat-tok-secret-999", &[]);
        let scrubbed = inner.redact_control_response(json!({
            "rawMaxTokens": 200000,
            "totalTokens": 42000,
            "credentials": { "raw": "plain-secret-inside-object" },
            "authToken": ["plain-secret-inside-array"],
            "token": "plain-secret-string",
            "note goat-tok-secret-999": "v1",
            "note [redacted]": "v_collide",
            "header sk-proj-ABCDEFGHIJKLMNOP1234": "v2",
            "nested": {
                "note": "session goat-tok-secret-999"
            }
        }));
        assert_eq!(scrubbed["rawMaxTokens"], json!(200000));
        assert_eq!(scrubbed["totalTokens"], json!(42000));
        assert_eq!(scrubbed["credentials"], json!("[REDACTED]"));
        assert_eq!(scrubbed["authToken"], json!("[REDACTED]"));
        assert_eq!(scrubbed["token"], json!("[REDACTED]"));
        let obj = scrubbed.as_object().unwrap();
        assert!(obj.contains_key("note [redacted]"), "{scrubbed}");
        assert!(
            obj.contains_key("note [redacted] 2"),
            "colliding redacted keys must be kept apart via insert_apart: {scrubbed}"
        );
        assert_eq!(obj.get("header [REDACTED]"), Some(&json!("v2")));
        let serialized = scrubbed.to_string();
        assert!(
            !serialized.contains("plain-secret-inside-object"),
            "{serialized}"
        );
        assert!(
            !serialized.contains("plain-secret-inside-array"),
            "{serialized}"
        );
        assert!(!serialized.contains("goat-tok-secret-999"), "{serialized}");
        assert!(
            !serialized.contains("sk-proj-ABCDEFGHIJKLMNOP1234"),
            "{serialized}"
        );
    }

    #[tokio::test]
    async fn claude_mcp_elicitation_bridges_interactively_and_cancels_on_decline() {
        use goat2_engine_api::EngineSession as _;
        let (inner, mut events_rx, mut writer_rx) =
            tool_redaction_tests::setup_can_use_tool_inner(PermissionMode::Default);
        let session = ClaudeSession {
            inner: Arc::new(inner),
        };
        let written = Arc::new(Mutex::new(Vec::<Value>::new()));
        let written_bg = Arc::clone(&written);
        let drain_task = tokio::spawn(async move {
            while let Some(out) = writer_rx.recv().await {
                written_bg
                    .lock()
                    .unwrap()
                    .push(serde_json::from_str(&out.line).expect("valid json frame"));
                if let Some(ack) = out.ack {
                    let _ = ack.send(Ok(()));
                }
            }
        });

        // 1. URL elicitation opens as Approval request (NOT auto-declined!).
        session.inner.on_control_request(
            "elicit-url-1",
            &json!({
                "subtype": "elicitation",
                "mode": "url",
                "mcp_server_name": "github",
                "message": "Authorize GitHub access",
                "url": "https://github.com/login/oauth/authorize"
            }),
        );
        let evs = tool_redaction_tests::drain_events(&mut events_rx);
        assert!(
            evs.iter().any(|ev| matches!(
                ev,
                EngineEvent::RequestOpened { key, kind, .. }
                    if key == "elicit-url-1" && *kind == RequestKind::Approval
            )),
            "expected RequestOpened Approval for URL elicitation, got {evs:?}"
        );
        tokio::task::yield_now().await;
        assert!(
            written.lock().unwrap().is_empty(),
            "elicitation must wait for user instead of auto-declining"
        );
        session
            .answer_request(
                "elicit-url-1",
                RequestAnswer {
                    outcome: RequestOutcome::Decline,
                    text: None,
                    answers: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            written.lock().unwrap()[0]["response"]["response"]["action"],
            json!("cancel")
        );

        // 2. Form elicitation opens as Question and encodes typed content on Answered.
        session.inner.on_control_request(
            "elicit-form-2",
            &json!({
                "subtype": "elicitation",
                "mode": "form",
                "mcp_server_name": "deploy",
                "message": "Choose target environment",
                "requested_schema": {
                    "type": "object",
                    "properties": {
                        "env": { "type": "string", "title": "Environment", "enum": ["staging", "prod"] },
                        "dryRun": { "type": "boolean", "title": "Dry run" }
                    },
                    "required": ["env"]
                }
            }),
        );
        let evs2 = tool_redaction_tests::drain_events(&mut events_rx);
        assert!(
            evs2.iter().any(|ev| matches!(
                ev,
                EngineEvent::RequestOpened { key, kind, .. }
                    if key == "elicit-form-2" && *kind == RequestKind::Question
            )),
            "expected RequestOpened Question for form elicitation, got {evs2:?}"
        );
        let mut answers = serde_json::Map::new();
        answers.insert("env".into(), json!("staging"));
        answers.insert("dryRun".into(), json!("true"));
        session
            .answer_request(
                "elicit-form-2",
                RequestAnswer {
                    outcome: RequestOutcome::Answered,
                    text: None,
                    answers: Some(answers),
                },
            )
            .await
            .unwrap();
        let frame2 = written.lock().unwrap()[1].clone();
        assert_eq!(frame2["response"]["response"]["action"], json!("accept"));
        assert_eq!(
            frame2["response"]["response"]["content"],
            json!({"env": "staging", "dryRun": true})
        );
        drop(session);
        let _ = drain_task.await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn claude_session_survives_non_utf8_stdout_line() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "goat2-claude-nonutf8-{}-{}",
            std::process::id(),
            util::uuid()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_cli = dir.join("fake-claude");
        let script = r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    if frame.get("type") == "control_request":
        rid = frame["request_id"]
        sub = frame["request"].get("subtype")
        if sub == "initialize":
            # Emit a raw non-UTF-8 byte line before the valid initialize control_response.
            sys.stdout.buffer.write(b"noise \xff\xfe bytes\n")
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
        else:
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
        sys.stdout.buffer.write((json.dumps(resp) + "\n").encode("utf-8"))
        sys.stdout.buffer.flush()
"#;
        std::fs::write(&fake_cli, script).unwrap();
        std::fs::set_permissions(&fake_cli, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut opts = ClaudeEngineOptions::default();
        opts.launch.binary = fake_cli;
        opts.boot_timeout = Duration::from_secs(5);
        opts.mcp_registration_timeout = Duration::from_secs(5);
        let factory = ClaudeEngineFactory::new(opts);
        let spec = SessionSpec {
            provider_catalog_epoch: 0,
            thread_id: ThreadId::from("thread-nonutf8"),
            engine: goat2_contracts::EngineConfig {
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::from("claudeAgent"),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: ProviderInstanceId::from("claudeAgent"),
                    model: "claude-sonnet-5-5".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                cwd: dir.display().to_string(),
            },
            resume: None,
            mcp: goat2_engine_api::McpEndpoint {
                url: "http://127.0.0.1:4555/mcp".into(),
                bearer_token: "test-token".into(),
            },
            host_generation: 1,
            process_generation: 1,
            instructions: None,
            instance: None,
            external_mcp_servers: Vec::new(),
            native_subagent_limit: None,
            skills: Default::default(),
        };
        let started = factory.start(spec).await;
        let err = match started {
            Ok(handle) => {
                handle.session.shutdown().await;
                None
            }
            Err(err) => Some(err),
        };
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            err.is_none(),
            "Claude session must survive a non-UTF-8 byte line on stdout: {err:?}"
        );
    }

    #[tokio::test]
    async fn bounded_stdout_reader_drops_oversized_lines_and_handles_invalid_utf8() {
        let mut payload = Vec::new();
        // 1. Oversized line (> 64 bytes) spanning multiple chunks, terminated by \n.
        payload.extend_from_slice(&[b'x'; 200]);
        payload.push(b'\n');
        // 2. Valid JSON line after oversized line (with CRLF).
        payload.extend_from_slice(b"{\"type\":\"system\",\"ok\":1}\r\n");
        // 3. Valid-length line containing invalid UTF-8 bytes.
        payload.extend_from_slice(b"{\"raw\":\"hi\xff\xfethere\"}\n");
        // 4. Trailing valid line without final newline.
        payload.extend_from_slice(b"{\"type\":\"result\",\"ok\":2}");

        let mut lines = Vec::new();
        let mut oversized = Vec::new();
        read_bounded_lines(
            std::io::Cursor::new(payload),
            64,
            |line| lines.push(line.to_owned()),
            |dropped| oversized.push(dropped),
        )
        .await
        .unwrap();

        assert_eq!(oversized, vec![200]);
        assert_eq!(
            lines,
            vec![
                "{\"type\":\"system\",\"ok\":1}",
                "{\"raw\":\"hi\u{FFFD}\u{FFFD}there\"}",
                "{\"type\":\"result\",\"ok\":2}",
            ]
        );
    }
}

fn elicitation_form_questions(
    schema: &Value,
    fallback_message: &str,
) -> Vec<goat2_contracts::UserInputQuestion> {
    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    if props.is_empty() {
        return Vec::new();
    }
    let required: std::collections::HashSet<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    props
        .iter()
        .map(|(key, field)| {
            let header = field
                .get("title")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(key.as_str())
                .to_owned();
            let question = field
                .get("description")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    if props.len() == 1 {
                        fallback_message.to_owned()
                    } else {
                        header.clone()
                    }
                });
            let mut options = Vec::new();
            if let Some(one_of) = field.get("oneOf").and_then(Value::as_array) {
                for entry in one_of {
                    if let Some(val) = entry.get("const").and_then(Value::as_str) {
                        let label = entry
                            .get("title")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(val)
                            .to_owned();
                        options.push(goat2_contracts::UserInputOption {
                            label: label.clone(),
                            description: label,
                            value: Some(val.to_owned()),
                            preview: None,
                        });
                    }
                }
            } else if let Some(enums) = field.get("enum").and_then(Value::as_array) {
                let enum_names = field.get("enumNames").and_then(Value::as_array);
                for (idx, val) in enums.iter().enumerate() {
                    if let Some(v) = val.as_str() {
                        let label = enum_names
                            .and_then(|n| n.get(idx))
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(v)
                            .to_owned();
                        options.push(goat2_contracts::UserInputOption {
                            label: label.clone(),
                            description: label,
                            value: Some(v.to_owned()),
                            preview: None,
                        });
                    }
                }
            } else if field.get("type").and_then(Value::as_str) == Some("boolean") {
                for (val, label) in [("true", "Yes"), ("false", "No")] {
                    options.push(goat2_contracts::UserInputOption {
                        label: label.to_owned(),
                        description: label.to_owned(),
                        value: Some(val.to_owned()),
                        preview: None,
                    });
                }
            }
            let allow_custom_answer = options.is_empty();
            let initial_answer = field.get("default").and_then(|v| match v {
                Value::String(s) => Some(s.clone()),
                Value::Bool(b) => Some(b.to_string()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            });
            goat2_contracts::UserInputQuestion {
                id: key.clone(),
                header,
                question,
                options,
                multi_select: Some(false),
                allow_custom_answer: Some(allow_custom_answer),
                initial_answer,
                required: Some(required.contains(key.as_str())),
            }
        })
        .collect()
}

fn elicitation_default_content(schema: &Value) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    if let Some(props) = schema.get("properties").and_then(Value::as_object) {
        for (key, field) in props {
            if let Some(def) = field.get("default").filter(|v| !v.is_null()) {
                out.insert(key.clone(), def.clone());
            }
        }
    }
    out
}

fn elicitation_answers_to_content(
    schema: &Value,
    answers: &serde_json::Map<String, Value>,
) -> serde_json::Map<String, Value> {
    let mut out = elicitation_default_content(schema);
    let props = schema.get("properties").and_then(Value::as_object);
    for (key, val) in answers {
        let field_type = props
            .and_then(|p| p.get(key))
            .and_then(|f| f.get("type"))
            .and_then(Value::as_str);
        let coerced = match (field_type, val) {
            (Some("boolean"), Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
                "true" | "yes" | "1" => Value::Bool(true),
                "false" | "no" | "0" => Value::Bool(false),
                _ => val.clone(),
            },
            (Some("integer"), Value::String(s)) => s
                .trim()
                .parse::<i64>()
                .map(Value::from)
                .unwrap_or_else(|_| val.clone()),
            (Some("number"), Value::String(s)) => s
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .unwrap_or_else(|| val.clone()),
            _ => val.clone(),
        };
        out.insert(key.clone(), coerced);
    }
    out
}

#[cfg(test)]
mod subagent_trace_tests {
    use super::*;

    #[test]
    fn claude_subagent_trace_captures_model_steps_duration_and_redacts() {
        let mut trace = SubagentTrace::new(
            1_795_953_000_000,
            sanitize_subagent_name("claude-sonnet-4-5", 200),
            Some("Audit secret-token-xyz"),
        );
        trace.push_step(SubagentTraceStep {
            kind: goat2_contracts::SubagentStepKind::Model,
            at_ms: 1_795_953_002_000,
            model: Some("claude-sonnet-4-5".into()),
            text: Some("Inspecting files".into()),
            tools: vec!["Read".into()],
            error: false,
        });
        trace.push_step(SubagentTraceStep {
            kind: goat2_contracts::SubagentStepKind::ToolOutput,
            at_ms: 1_795_953_004_000,
            model: None,
            text: Some("saw secret-token-xyz".into()),
            tools: Vec::new(),
            error: false,
        });
        trace.result = Some("Finished with secret-token-xyz".into());

        let detail = trace.to_detail(&|s| s.replace("secret-token-xyz", "[REDACTED]"));
        assert_eq!(detail.model.as_deref(), Some("claude-sonnet-4-5"));
        assert_eq!(detail.duration_ms, Some(4_000));
        assert_eq!(detail.result.as_deref(), Some("Finished with [REDACTED]"));
        assert_eq!(detail.activity.steps.len(), 3);
        assert!(
            detail.activity.steps[0]
                .text
                .as_deref()
                .unwrap()
                .contains("[REDACTED]")
        );
        assert!(
            detail.activity.steps[2]
                .text
                .as_deref()
                .unwrap()
                .contains("[REDACTED]")
        );
    }
}
