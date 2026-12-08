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
            can_authenticate: cfg!(any(unix, windows)),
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

mod inner_control;
mod inner_messages;
mod inner_process;
mod inner_system;
mod inner_turns;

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

mod session;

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
            ..SessionSpec::new(
                ThreadId::from("thr-claude-mcp"),
                goat2_contracts::EngineConfig {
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
                goat2_engine_api::McpEndpoint {
                    url: "http://127.0.0.1:4242/mcp".into(),
                    bearer_token: "goat-claude-tok-012345".into(),
                },
            )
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
            instance: Some(target),
            ..SessionSpec::new(
                ThreadId::from("thr-claude-usage"),
                goat2_contracts::EngineConfig {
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
                goat2_engine_api::McpEndpoint {
                    url: "http://127.0.0.1:4242/mcp".into(),
                    bearer_token: "goat-claude-tok-012345".into(),
                },
            )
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
            instance: Some(target.clone()),
            ..SessionSpec::new(
                ThreadId::from("thr-claude-pre-probe"),
                goat2_contracts::EngineConfig {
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
                goat2_engine_api::McpEndpoint {
                    url: "http://127.0.0.1:4242/mcp".into(),
                    bearer_token: "goat-claude-tok-012345".into(),
                },
            )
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
        let settings = TurnSettings::new(
            goat2_contracts::ModelSelection {
                instance_id: ProviderInstanceId::new("claudeAgent"),
                model: "claude-sonnet-4-5".into(),
                options: None,
            },
            goat2_contracts::RuntimeMode::ApprovalRequired,
        );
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
            instance: Some(target),
            ..SessionSpec::new(
                ThreadId::from("thr-claude-bedrock-route"),
                goat2_contracts::EngineConfig {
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
                goat2_engine_api::McpEndpoint {
                    url: "http://127.0.0.1:4242/mcp".into(),
                    bearer_token: "goat-claude-tok-012345".into(),
                },
            )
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
            instance: Some(target.clone()),
            ..SessionSpec::new(
                ThreadId::from("thr-claude-p2-1"),
                goat2_contracts::EngineConfig {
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
                goat2_engine_api::McpEndpoint {
                    url: "http://127.0.0.1:4242/mcp".into(),
                    bearer_token: "goat-claude-tok-012345".into(),
                },
            )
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
        let settings = TurnSettings::new(
            goat2_contracts::ModelSelection {
                instance_id: ProviderInstanceId::new("claudeAgent"),
                model: "claude-sonnet-4-5".into(),
                options: None,
            },
            goat2_contracts::RuntimeMode::ApprovalRequired,
        );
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

        let spec = SessionSpec::new(
            ThreadId::from("thr-claude-ctrl"),
            goat2_contracts::EngineConfig {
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
            goat2_engine_api::McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "goat-ctrl-tok-987654".into(),
            },
        );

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
        let spec = SessionSpec::new(
            ThreadId::from("thread-nonutf8"),
            goat2_contracts::EngineConfig {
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
            goat2_engine_api::McpEndpoint {
                url: "http://127.0.0.1:4555/mcp".into(),
                bearer_token: "test-token".into(),
            },
        );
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
