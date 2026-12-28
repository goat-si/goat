//! Pi RPC process and session lifecycle, ported from v1 rpc.ts and adapter.ts.
use super::{
    events::{PermissionPrompt, Translator},
    extension,
    pre_compaction::{PreCompactionCoordinator, PreCompactionPolicy},
    resolve_launch_args,
};
use crate::{
    attachments::AttachmentResolver,
    jsonl::{CallError, Connection, Dialect, Inbound, RemoteError, WriteCancel},
    process::{ChildProcess, Launch, group_rss_bytes_of},
};
use async_trait::async_trait;
use goat2_contracts::{
    EngineDriver, EngineRef, InputId, ProviderCapabilities, ProviderOptionSelectionValue,
    ProviderProbeResult, RequestOutcome, RuntimeMode, ThreadId,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineSession,
    ProviderTarget, RequestAnswer, SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SendPermit,
    SendRefused, SessionSpec, SteerResult, SteerStatus, TurnSettings, TurnStartResult,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Mutex, mpsc, oneshot};

mod engine;
mod factory;
mod image_retry;
mod lifecycle;
mod omo;
mod program;
mod prompt;
mod pump;
mod state_lock;
mod teardown;
mod turn_control;

#[cfg(test)]
mod dialog_lifecycle_tests;

pub(super) use factory::{base_launch, exit_when_idle};
use lifecycle::{AskError, EngineState, OwedWork, StateReply, ask_state, read_within};
pub(super) use omo::{MODEL_SCOPE, capabilities, model_scope_missing};
use program::SpawnedProgram;
use prompt::*;
use pump::*;
pub(super) use pump::{spawn, spawn_discovery};
use state_lock::{SessionFlags, StateGuard, StateLock};

const TIMEOUT: Duration = Duration::from_secs(30);
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// The wait for a state answer before an unanswered prompt ends the engine.
const ACK_READ: Duration = Duration::from_secs(10);
const PROBE_RETRY_DELAY: Duration = Duration::from_millis(100);
const PROBE_ATTEMPTS: u8 = 3;
static CUSTOM_TOTAL: AtomicU64 = AtomicU64::new(0);
#[derive(Default)]
struct CustomAnswers {
    queues: HashMap<String, VecDeque<String>>,
    total: u64,
}
impl CustomAnswers {
    fn clear(&mut self) {
        CUSTOM_TOTAL.fetch_sub(self.total, Ordering::Relaxed);
        self.total = 0;
        self.queues.clear();
    }
}
impl Drop for CustomAnswers {
    fn drop(&mut self) {
        self.clear();
    }
}
/// Screen tool and generic `goat_call` confirmations must never be cached across calls on
/// `AcceptForSession` (matching Claude's `suppress_always_allow`): a scrubbed screen prompt or
/// `goat_call` key cannot distinguish different future cells. mhc permission prompts carry the
/// tool and its details in the title; one whose only pattern is `*` names no operation, so
/// approving it for the session would approve every later call of that tool.
pub(super) fn is_non_cacheable_approval(title: &str, message: &str) -> bool {
    matches!(
        title,
        "Allow Screen tool?" | "Allow mcp__goat__goat_screen_run?" | "Allow mcp__goat__goat_call?"
    ) || title.starts_with("Permission required: mcp_goat_goat_screen_run")
        || title.starts_with("Permission required: mcp_goat_goat_call")
        || title.starts_with("Permission required: mcp__goat__")
        || (title.starts_with("Permission required: ")
            && title
                .rsplit_once("\n\nPatterns:\n")
                .is_some_and(|(_, patterns)| patterns.lines().eq(["  - *"])))
        || message.contains("goat_screen_run")
        || message.contains("screen.run")
        || message.contains("Tool: goat.goat_call")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PiProfile {
    Pi,
    Omo,
    Mhc,
}
impl PiProfile {
    fn driver(self) -> EngineDriver {
        match self {
            Self::Pi => EngineDriver::Pi,
            Self::Omo => EngineDriver::Omo,
            Self::Mhc => EngineDriver::Mhc,
        }
    }
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Pi => "Pi",
            Self::Omo => "OmO",
            Self::Mhc => "mhc",
        }
    }
    /// The name its program is looked for under.
    pub fn binary(self) -> &'static str {
        match self {
            Self::Pi => "pi",
            Self::Omo => "omo",
            Self::Mhc => "mhc",
        }
    }
}
/// A factory for Pi or its OmO and mhc profiles.
pub struct PiFactory {
    profile: PiProfile,
    binary: PathBuf,
    cache_dir: Option<PathBuf>,
    attachments: Option<AttachmentResolver>,
    pre_compaction: Arc<PreCompactionCoordinator>,
}
impl PiFactory {
    /// Construct a Pi-family factory for the corresponding engine driver.
    pub fn for_driver(driver: EngineDriver) -> Option<Self> {
        match driver {
            EngineDriver::Pi => Some(Self::new(PiProfile::Pi)),
            EngineDriver::Omo => Some(Self::new(PiProfile::Omo)),
            EngineDriver::Mhc => Some(Self::new(PiProfile::Mhc)),
            _ => None,
        }
    }
    pub fn new(profile: PiProfile) -> Self {
        Self {
            profile,
            binary: profile.binary().into(),
            cache_dir: None,
            attachments: None,
            pre_compaction: Arc::new(PreCompactionCoordinator::new()),
        }
    }
    /// Override the pre-compaction coordinator (e.g. with a deterministic test clock).
    pub fn with_pre_compaction_coordinator(
        mut self,
        coordinator: Arc<PreCompactionCoordinator>,
    ) -> Self {
        self.pre_compaction = coordinator;
        self
    }
    /// Override the executable for probes as well as sessions.
    pub fn with_binary(mut self, binary: impl Into<PathBuf>) -> Self {
        self.binary = binary.into();
        self
    }
    /// Use a specific cache directory for the materialized extension.
    pub fn with_cache_dir(mut self, cache_dir: impl Into<PathBuf>) -> Self {
        self.cache_dir = Some(cache_dir.into());
        self
    }
    /// Resolve saved attachments for this session's thread.
    pub fn with_attachment_resolver(mut self, resolver: AttachmentResolver) -> Self {
        self.attachments = Some(resolver);
        self
    }
    pub(super) fn profile(&self) -> PiProfile {
        self.profile
    }
    pub(super) fn binary(&self) -> &std::path::Path {
        &self.binary
    }
    /// [EngineFactory::probe_instance] plus Pi's skills and slash commands ([crate::catalog]): the
    /// machine lists from the probe's `get_commands`, or with `cwd` that folder's, from a
    /// `get_commands` run in it (v1 provider-pi/src/server/driver.ts:271-297 @916b5ccc1b2).
    pub async fn probe_instance_with_catalog(
        &self,
        target: &ProviderTarget,
        cwd: Option<&std::path::Path>,
    ) -> Result<(ProviderProbeResult, crate::catalog::ProbeCatalogUpdate), EngineError> {
        let (binary, env) = self.probe_launch(target);
        let (probe, machine, binary) = super::probe::probe(&binary, self.profile, &env).await?;
        let probe = self.with_probe_commands(probe, &machine);
        let Some(cwd) = cwd else {
            return Ok((probe, machine));
        };
        // No launchable machine CLI means the folder read failed too. Never
        // resolve the original bare name again against a workspace's cwd.
        let folder = if probe.installed
            && let Ok(catalog) =
                super::probe::discover_commands_for_cwd(&binary, self.profile, &env, cwd).await
        {
            crate::catalog::ProbeCatalogUpdate::Listed(catalog)
        } else {
            // driver.ts:281-289.
            crate::catalog::ProbeCatalogUpdate::Failed(format!(
                "Failed to discover {} workspace commands.",
                self.profile.name()
            ))
        };
        Ok((probe, folder))
    }
    fn with_probe_commands(
        &self,
        mut probe: ProviderProbeResult,
        catalog: &crate::catalog::ProbeCatalogUpdate,
    ) -> ProviderProbeResult {
        if matches!(self.profile, PiProfile::Pi | PiProfile::Omo)
            && let crate::catalog::ProbeCatalogUpdate::Listed(catalog) = catalog
        {
            probe.slash_commands = Some(catalog.slash_commands.clone());
        }
        probe
    }
    /// The instance's own binary and environment (the host probes every instance this way).
    fn probe_launch(
        &self,
        target: &ProviderTarget,
    ) -> (PathBuf, std::collections::BTreeMap<String, String>) {
        let launch = target.launch.as_ref();
        let binary = launch
            .and_then(|l| l.binary.clone())
            .unwrap_or_else(|| self.binary.clone());
        (binary, launch.map(|l| l.env.clone()).unwrap_or_default())
    }
}

// v1 rpc.ts:311-333: string id and type response identify RPC replies.
struct PiDialect;
impl Dialect for PiDialect {
    fn response(&self, record: &Value) -> Option<(String, Result<Value, RemoteError>)> {
        if record.get("type")?.as_str()? != "response" {
            return None;
        }
        let id = record.get("id")?.as_str()?.to_owned();
        let result = if record.get("success").and_then(Value::as_bool) == Some(true) {
            Ok(record.get("data").cloned().unwrap_or(Value::Null))
        } else {
            let error = record.get("error");
            Err(RemoteError {
                code: None,
                message: error
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        error
                            .map(Value::to_string)
                            .unwrap_or_else(|| "request failed".into())
                    }),
            })
        };
        Some((id, result))
    }
}
pub(super) struct Client {
    conn: Arc<Connection>,
    next: AtomicU64,
}
impl Client {
    pub(super) async fn close_input(&self) {
        self.conn.close_input().await;
    }

    fn next_id(&self) -> String {
        format!("goat-{}", self.next.fetch_add(1, Ordering::Relaxed))
    }
    pub(super) async fn call(&self, mut record: Value) -> Result<Value, CallError> {
        let id = self.next_id();
        record["id"] = json!(id);
        self.conn.call(id, &record, TIMEOUT).await
    }
    pub(super) async fn call_bounded(
        &self,
        mut record: Value,
        timeout: Duration,
    ) -> Result<Value, CallError> {
        let id = self.next_id();
        record["id"] = json!(id);
        self.conn.call_bounded(id, &record, timeout).await
    }
    pub(super) async fn call_gated_bounded(
        &self,
        mut record: Value,
        gate: Arc<dyn SendGate>,
        timeout: Duration,
    ) -> Result<Value, CallError> {
        struct CancelOnDrop<'a>(&'a WriteCancel);
        impl Drop for CancelOnDrop<'_> {
            fn drop(&mut self) {
                self.0.cancel();
            }
        }
        let id = self.next_id();
        record["id"] = json!(id);
        let cancel = WriteCancel::new();
        let _guard = CancelOnDrop(&cancel);
        self.conn
            .call_gated_until(id, &record, gate, timeout, Some(&cancel))
            .await
    }
    /// Write `record`; under `permit` when there is one (P0-01.8: the writer holds it across
    /// the write and its flush, [Connection::send_with_permit]).
    async fn send_under(
        &self,
        record: &Value,
        permit: Option<SendPermit>,
    ) -> Result<(), CallError> {
        match permit {
            Some(permit) => self.conn.send_with_permit(record, permit).await,
            None => self.conn.send(record).await,
        }
    }
}
enum PendingPrompt {
    Start(Option<Box<image_retry::ImagePrompt>>),
    // A rejection ended the acknowledgement deadline. No write is outstanding.
    ResizingStart,
    Steer(
        oneshot::Sender<Result<(), String>>,
        Option<Box<image_retry::ImagePrompt>>,
    ),
    CompactStart,
    /// A compact steer, answered Accepted once written (v1 adapter.ts:2946-2962) and settled by
    /// compaction_start, its reply, or the turn ending.
    CompactSteer,
    /// Pi has taken a compact (its compaction_start arrived); Pi replies only when compaction
    /// ends, so nothing waits on this reply except turn settlement. `start` marks the turn's
    /// own compact.
    CompactTaken {
        start: bool,
    },
}
enum Form {
    Permission(Box<PermissionPrompt>),
    Questions(Vec<goat2_contracts::UserInputQuestion>),
}
struct UiRequest {
    runless: bool,
    method: String,
    /// What the dialog is when its answer is not plain text: a permission prompt or a question set.
    form: Option<Form>,
    approval_key: (String, String),
    token: String,
    deadline: Option<tokio::time::Instant>,
    expiry: Option<tokio::task::AbortHandle>,
    route: Option<super::dialog::Route>,
}
impl Drop for UiRequest {
    fn drop(&mut self) {
        if let Some(expiry) = &self.expiry {
            expiry.abort();
        }
    }
}
struct Shared {
    session_file: String,
    turn: Option<String>,
    last_turn: Option<String>,
    unowned: bool,
    wake: Option<(String, Vec<Value>)>,
    requests: HashMap<String, UiRequest>,
    approvals: HashSet<(String, String)>,
    custom: CustomAnswers,
    pending_prompts: HashMap<String, PendingPrompt>,
    steer_inputs: HashMap<String, Vec<InputId>>,
    unread_steers: VecDeque<Vec<InputId>>,
    idle_probe: Option<String>,
    probe_attempt: u8,
    /// Exited was sent: the session is over. Nothing is written to Pi or emitted after it, and
    /// every command declines (set only by [Shared::exit]).
    exited: bool,
    process: Arc<Mutex<ChildProcess>>,
    settled: Option<Value>,
    saw_activity: bool,
    /// The agent started and has not settled since.
    agent_running: bool,
    command_candidate: bool,
    /// The start prompt's own user message is still to come; it must not read a queued steer.
    start_user_pending: bool,
    compacting: bool,
    /// A start Pi rejected while a written compact steer was still unanswered: the turn stays
    /// open until Pi answers that compact (Pi may still run it), then fails with this reason.
    deferred_failure: Option<String>,
    abort_pending: bool,
    abort_generation: u64,
    barriers: HashMap<String, oneshot::Sender<StateReply>>,
    /// GOAT's extension reports its approval gate running in this session.
    goat_gate: bool,
    /// Tool calls whose native prompt was approved, until GOAT's own gate asks about them.
    approved_calls: HashSet<String>,
    /// Denied prompts whose reply is still to come; it settles the prompts the denial refused.
    denied: HashSet<String>,
    /// How much work the engine lists that runs past its turn (its latest background_set).
    background_items: u64,
    /// What the engine last said its session still waits for.
    owed: OwedWork,
    flags: SessionFlags,
    translator: Translator,
}
/// More approved calls than one turn has open at once.
const MAX_APPROVED_CALLS: usize = 256;
impl Shared {
    /// Forget what belonged to the turn that ended; session requests stay open.
    fn end_turn_requests(&mut self) {
        self.requests.retain(|_, request| request.runless);
        self.custom.clear();
        self.approved_calls.clear();
        self.denied.clear();
    }
    /// Record that the prompt for a tool call was approved.
    fn approve_call(&mut self, call: Option<String>) {
        if let Some(call) = call
            && self.approved_calls.len() < MAX_APPROVED_CALLS
        {
            self.approved_calls.insert(call);
        }
    }
    /// [Self::exit] with a sentence about the engine, under its name.
    fn exit_saying(
        &mut self,
        words: &str,
        tx: &mpsc::UnboundedSender<EngineEvent>,
    ) -> Option<Arc<Mutex<ChildProcess>>> {
        self.exit(format!("{} {words}", self.translator.name()), tx)
    }
    /// Ends the session: settle accepted steers, clear pending work, send the one Exited, and
    /// return Pi's process for the caller to stop. None when Exited was already sent.
    fn exit(
        &mut self,
        reason: impl Into<String>,
        tx: &mpsc::UnboundedSender<EngineEvent>,
    ) -> Option<Arc<Mutex<ChildProcess>>> {
        if self.exited {
            return None;
        }
        self.cancel_unread(tx);
        self.exited = true;
        // Before the event: a message sent on reading it must not reach this session.
        self.flags.exited.store(true, Ordering::SeqCst);
        self.pending_prompts.clear();
        self.steer_inputs.clear();
        self.idle_probe = None;
        self.requests.clear();
        self.custom.clear();
        self.barriers.clear();
        self.turn = None;
        for event in self.translator.end_omo_work() {
            let _ = tx.send(event);
        }
        let _ = tx.send(EngineEvent::Exited {
            reason: reason.into(),
        });
        Some(self.process.clone())
    }
    /// A compact steer written to Pi whose compact reply has not come yet.
    fn written_compact_steers(&self) -> bool {
        self.pending_prompts.values().any(|pending| {
            matches!(
                pending,
                PendingPrompt::CompactSteer | PendingPrompt::CompactTaken { start: false }
            )
        })
    }
    /// End the turn as failed: settle unread steers first, then report the failure.
    fn fail_turn(&mut self, turn: &str, reason: &str, tx: &mpsc::UnboundedSender<EngineEvent>) {
        if self.agent_running {
            self.unowned = true;
        }
        self.translator.fail(reason);
        let mut events = Vec::new();
        events.extend(
            self.translator
                .translate(&json!({"type":"agent_settled"}), turn),
        );
        self.cancel_unread(tx);
        // Steers still awaiting Pi's ack cannot be settled in this turn any more: their
        // steer() answers Unknown, never Accepted.
        self.pending_prompts.clear();
        self.steer_inputs.clear();
        self.deferred_failure = None;
        self.turn = None;
        self.end_turn_requests();
        for event in events {
            let _ = tx.send(event);
        }
    }
    fn cancel_unread(&mut self, tx: &mpsc::UnboundedSender<EngineEvent>) {
        let name = self.translator.name();
        if let Some(turn_id) = &self.turn {
            let compact: Vec<String> = self
                .pending_prompts
                .iter()
                .filter(|(_, pending)| matches!(pending, PendingPrompt::CompactSteer))
                .map(|(id, _)| id.clone())
                .collect();
            for id in compact {
                self.pending_prompts.remove(&id);
                if let Some(input_ids) = self.steer_inputs.remove(&id) {
                    let _ = tx.send(EngineEvent::SteerUpdated {
                        turn_id: turn_id.clone(),
                        input_ids,
                        status: SteerStatus::Cancelled {
                            reason: format!("{name} turn ended before the compact ran"),
                        },
                    });
                }
            }
            for input_ids in self.unread_steers.drain(..) {
                let _ = tx.send(EngineEvent::SteerUpdated {
                    turn_id: turn_id.clone(),
                    input_ids,
                    status: SteerStatus::Cancelled {
                        reason: format!("{name} turn ended before reading the steer"),
                    },
                });
            }
        }
    }
}
struct PiSession {
    client: Arc<Client>,
    process: Arc<Mutex<ChildProcess>>,
    pgid: u32,
    shared: Arc<StateLock>,
    flags: SessionFlags,
    /// Set by a forced stop: an ordinary one under way lets go of the process.
    forced: tokio::sync::watch::Sender<bool>,
    /// Idle checks in a row that got no answer ([PiSession::needed_now]).
    unanswered_reads: AtomicU64,
    /// [PiSession::dropped_work] was answered.
    told_dropped_work: std::sync::atomic::AtomicBool,
    program: SpawnedProgram,
    redaction: crate::event_redaction::EngineRedaction,
    events: mpsc::UnboundedSender<EngineEvent>,
    next_turn: AtomicU64,
    turn_prefix: String,
    runtime_mode: RuntimeMode,
    interaction_mode: goat2_contracts::ProviderInteractionMode,
    preamble: Mutex<Option<String>>,
    /// P0-01.8: the gate the session was started with (its instructions carry GOAT memory);
    /// a turn start the host passes no gate for goes through it ([PiSession::start_turn_gated]).
    gate: Option<Arc<dyn SendGate>>,
    command_lock: Mutex<()>,
    baseline_model: Option<(String, String)>,
    baseline_thinking: Option<String>,
    service_tier: Mutex<omo::AppliedTier>,
    profile: PiProfile,
    /// What the engine said it supports (get_protocol_info); empty when it was not asked.
    host_capabilities: HashSet<String>,
    thread_id: ThreadId,
    provider_instance_id: String,
    pre_compaction: Arc<PreCompactionCoordinator>,
    pre_compaction_policy: PreCompactionPolicy,
    cwd: PathBuf,
    attachments: Option<AttachmentResolver>,
    /// Removed when the session is dropped (v1 makeTempFileScoped).
    _subagent_gate: Option<extension::SubagentGate>,
    /// Private per-session external MCP config file, removed on drop.
    _external_mcp_config: Option<extension::ExternalMcpConfigFile>,
}

/// Collect longest-first secret needles (GOAT MCP bearer token + redactable external MCP secrets,
/// plus bare bearer tokens >= 8 chars) to scrub from Pi events before they leave the driver.
/// The path of private_config, a file only the engine should read (mhc's --mcp-config), is one of
/// them, as given and as the system resolves it.
fn collect_pi_redaction_secrets(
    spec: &SessionSpec,
    private_config: Option<&std::path::Path>,
) -> Vec<String> {
    let mut needles = Vec::new();
    for path in private_config
        .into_iter()
        .flat_map(|path| [Some(path.to_owned()), path.canonicalize().ok()])
        .flatten()
    {
        needles.push(path.to_string_lossy().into_owned());
    }
    if !spec.mcp.bearer_token.trim().is_empty() {
        needles.push(spec.mcp.bearer_token.clone());
    }
    for value in spec
        .external_mcp_servers
        .iter()
        .flat_map(goat2_engine_api::ResolvedExternalMcpServer::redactable_secret_values)
    {
        needles.push(value.to_owned());
        let trimmed = value.trim();
        if trimmed.len() > 7
            && trimmed[..7].eq_ignore_ascii_case("bearer ")
            && let Some(token) = trimmed[7..].split_whitespace().next()
            && token.len() >= 8
        {
            needles.push(token.to_owned());
        }
    }
    needles.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    needles.dedup();
    needles
}
/// A call failure as GOAT may store it: Pi's own error text is never passed on.
pub(super) fn call_reason(name: &str, error: &CallError) -> String {
    match error {
        CallError::Remote(_) => format!("{name} rejected the request."),
        other => other.to_string(),
    }
}
impl PiSession {
    /// A sentence about the engine, under the name the person knows it by.
    fn says(&self, words: &str) -> String {
        format!("{} {words}", self.profile.name())
    }
    fn err(&self, error: CallError) -> EngineError {
        EngineError::Transport(call_reason(self.profile.name(), &error))
    }
}
fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        output.push(TABLE[((n >> 18) & 63) as usize] as char);
        output.push(TABLE[((n >> 12) & 63) as usize] as char);
        output.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        output.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    output
}
