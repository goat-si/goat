//! Pi RPC process and session lifecycle, ported from v1 rpc.ts and adapter.ts.
use super::{events::Translator, extension, resolve_launch_args};
use crate::{
    helper::AttachmentResolver,
    jsonl::{CallError, Connection, Dialect, Inbound, RemoteError},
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

const TIMEOUT: Duration = Duration::from_secs(30);
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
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
/// `goat_call` key cannot distinguish different future cells.
fn is_non_cacheable_approval(title: &str, message: &str) -> bool {
    matches!(
        title,
        "Allow Screen tool?" | "Allow mcp__goat__goat_screen_run?" | "Allow mcp__goat__goat_call?"
    ) || message.contains("goat_screen_run")
        || message.contains("screen.run")
        || message.contains("Tool: goat.goat_call")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PiProfile {
    Pi,
    Omo,
}
impl PiProfile {
    fn driver(self) -> EngineDriver {
        match self {
            Self::Pi => EngineDriver::Pi,
            Self::Omo => EngineDriver::Omo,
        }
    }
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Pi => "Pi",
            Self::Omo => "OmO",
        }
    }
    pub(super) fn binary(self) -> &'static str {
        match self {
            Self::Pi => "pi",
            Self::Omo => "omo",
        }
    }
}
/// A factory for Pi or its OmO profile.
pub struct PiFactory {
    profile: PiProfile,
    binary: PathBuf,
    cache_dir: Option<PathBuf>,
    attachments: Option<AttachmentResolver>,
}
impl PiFactory {
    /// Construct a Pi-family factory for the corresponding engine driver.
    pub fn for_driver(driver: EngineDriver) -> Option<Self> {
        match driver {
            EngineDriver::Pi => Some(Self::new(PiProfile::Pi)),
            EngineDriver::Omo => Some(Self::new(PiProfile::Omo)),
            _ => None,
        }
    }
    pub fn new(profile: PiProfile) -> Self {
        Self {
            profile,
            binary: profile.binary().into(),
            cache_dir: None,
            attachments: None,
        }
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
        let (probe, machine) = super::probe::probe(&binary, self.profile, &env).await?;
        let probe = self.with_probe_commands(probe, &machine);
        let Some(cwd) = cwd else {
            return Ok((probe, machine));
        };
        let folder =
            match super::probe::discover_commands_for_cwd(&binary, self.profile, &env, cwd).await {
                Ok(catalog) => crate::catalog::ProbeCatalogUpdate::Listed(catalog),
                // driver.ts:281-289.
                Err(_) => crate::catalog::ProbeCatalogUpdate::Failed(format!(
                    "Failed to discover {} workspace commands.",
                    self.profile.name()
                )),
            };
        Ok((probe, folder))
    }
    fn with_probe_commands(
        &self,
        mut probe: ProviderProbeResult,
        catalog: &crate::catalog::ProbeCatalogUpdate,
    ) -> ProviderProbeResult {
        if self.profile == PiProfile::Pi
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
                            .unwrap_or_else(|| "Pi request failed".into())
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
    fn next_id(&self) -> String {
        format!("goat-{}", self.next.fetch_add(1, Ordering::Relaxed))
    }
    pub(super) async fn call(&self, mut record: Value) -> Result<Value, CallError> {
        let id = self.next_id();
        record["id"] = json!(id);
        self.conn.call(id, &record, TIMEOUT).await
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
    Start,
    Steer(oneshot::Sender<Result<(), String>>),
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
struct UiRequest {
    runless: bool,
    method: String,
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
    command_candidate: bool,
    /// The start prompt's own user message is still to come; it must not read a queued steer.
    start_user_pending: bool,
    compacting: bool,
    /// A start Pi rejected while a written compact steer was still unanswered: the turn stays
    /// open until Pi answers that compact (Pi may still run it), then fails with this reason.
    deferred_failure: Option<String>,
    abort_pending: bool,
    barriers: HashMap<String, oneshot::Sender<bool>>,
    translator: Translator,
}
impl Shared {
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
        self.pending_prompts.clear();
        self.steer_inputs.clear();
        self.idle_probe = None;
        self.requests.clear();
        self.custom.clear();
        self.barriers.clear();
        self.turn = None;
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
        if self.saw_activity {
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
        self.requests.retain(|_, request| request.runless);
        self.custom.clear();
        for event in events {
            let _ = tx.send(event);
        }
    }
    fn cancel_unread(&mut self, tx: &mpsc::UnboundedSender<EngineEvent>) {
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
                            reason: "Pi turn ended before the compact ran".into(),
                        },
                    });
                }
            }
            for input_ids in self.unread_steers.drain(..) {
                let _ = tx.send(EngineEvent::SteerUpdated {
                    turn_id: turn_id.clone(),
                    input_ids,
                    status: SteerStatus::Cancelled {
                        reason: "Pi turn ended before reading the steer".into(),
                    },
                });
            }
        }
    }
}
fn compact_command(inputs: &[EngineInput]) -> Option<Option<String>> {
    match inputs {
        [
            EngineInput {
                kind: goat2_engine_api::EngineInputKind::Compact { instructions },
                ..
            },
        ] => Some((!instructions.is_empty()).then(|| instructions.clone())),
        _ => None,
    }
}
fn mixed_compact(inputs: &[EngineInput]) -> bool {
    inputs.len() != 1
        && inputs.iter().any(|input| {
            matches!(
                input.kind,
                goat2_engine_api::EngineInputKind::Compact { .. }
            )
        })
}
fn compact_record(id: &str, instructions: Option<String>) -> Value {
    let mut record = json!({"id":id,"type":"compact"});
    if let Some(instructions) = instructions {
        record["customInstructions"] = json!(instructions);
    }
    record
}

fn changed_session(state: &Shared, data: &Value) -> bool {
    data.get("sessionFile")
        .and_then(Value::as_str)
        .is_some_and(|file| !file.is_empty() && file != state.session_file)
}

/// Observed Pi RPC order: after a compact command Pi sends compaction_start (reason manual), and
/// the compact reply only when compaction ends. A manual compaction_start marks the oldest
/// untaken compact as taken: a compact steer is reported read, and the start watchdog stops.
fn take_compact(state: &mut Shared, turn_id: &str, tx: &mpsc::UnboundedSender<EngineEvent>) {
    let order = |id: &String| {
        id.rsplit('-')
            .next()
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(u64::MAX)
    };
    let Some(id) = state
        .pending_prompts
        .iter()
        .filter(|(_, pending)| {
            matches!(
                pending,
                PendingPrompt::CompactStart | PendingPrompt::CompactSteer
            )
        })
        .map(|(id, _)| id.clone())
        .min_by_key(|id| (order(id), id.clone()))
    else {
        return;
    };
    match state.pending_prompts.remove(&id) {
        Some(PendingPrompt::CompactSteer) => {
            if let Some(input_ids) = state.steer_inputs.remove(&id) {
                let _ = tx.send(EngineEvent::SteerUpdated {
                    turn_id: turn_id.to_owned(),
                    input_ids,
                    status: SteerStatus::Completed,
                });
            }
            state
                .pending_prompts
                .insert(id, PendingPrompt::CompactTaken { start: false });
        }
        Some(_) => {
            state
                .pending_prompts
                .insert(id, PendingPrompt::CompactTaken { start: true });
        }
        None => {}
    }
}

fn watch_start_ack(shared: Arc<Mutex<Shared>>, tx: mpsc::UnboundedSender<EngineEvent>, id: String) {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    tokio::spawn(async move {
        let mut deadline = deadline;
        loop {
            tokio::time::sleep_until(deadline).await;
            let mut state = shared.lock().await;
            if !matches!(
                state.pending_prompts.get(&id),
                Some(PendingPrompt::Start | PendingPrompt::CompactStart)
            ) {
                return;
            }
            if !state.requests.is_empty() {
                deadline = tokio::time::Instant::now() + TIMEOUT;
                continue;
            }
            let process = state.exit(
                "Pi did not acknowledge the prompt; delivery is unknown",
                &tx,
            );
            drop(state);
            if let Some(process) = process {
                process.lock().await.kill_group();
            }
            return;
        }
    });
}
struct PiSession {
    client: Arc<Client>,
    process: Arc<Mutex<ChildProcess>>,
    pgid: u32,
    shared: Arc<Mutex<Shared>>,
    events: mpsc::UnboundedSender<EngineEvent>,
    next_turn: AtomicU64,
    turn_prefix: String,
    runtime_mode: RuntimeMode,
    preamble: Mutex<Option<String>>,
    /// P0-01.8: the gate the session was started with (its instructions carry GOAT memory);
    /// a turn start the host passes no gate for goes through it ([PiSession::start_turn_gated]).
    gate: Option<Arc<dyn SendGate>>,
    command_lock: Mutex<()>,
    baseline_model: Option<(String, String)>,
    baseline_thinking: Option<String>,
    service_tier: Mutex<Option<String>>,
    thread_id: ThreadId,
    cwd: PathBuf,
    attachments: Option<AttachmentResolver>,
    /// Removed when the session is dropped (v1 makeTempFileScoped).
    _subagent_gate: Option<extension::SubagentGate>,
    /// Private per-session external MCP config file, removed on drop.
    _external_mcp_config: Option<extension::ExternalMcpConfigFile>,
}

/// Collect longest-first secret needles (GOAT MCP bearer token + redactable external MCP secrets,
/// plus bare bearer tokens >= 8 chars) to scrub from Pi events before they leave the driver.
fn collect_pi_redaction_secrets(spec: &SessionSpec) -> Vec<String> {
    let mut needles = Vec::new();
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
pub(super) fn call_reason(error: &CallError) -> String {
    match error {
        CallError::Remote(_) => "Pi rejected the request.".into(),
        other => other.to_string(),
    }
}
fn err(error: CallError) -> EngineError {
    EngineError::Transport(call_reason(&error))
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
async fn prompt_payload(
    inputs: &[EngineInput],
    thread: &ThreadId,
    cwd: &std::path::Path,
    resolver: Option<&AttachmentResolver>,
) -> Result<(String, Vec<Value>), String> {
    let mut message = inputs
        .iter()
        .map(|i| i.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut images = Vec::new();
    for attachment in inputs.iter().flat_map(|input| &input.attachments) {
        let kind = match attachment.kind {
            goat2_contracts::ChatAttachmentType::Image => "image",
            goat2_contracts::ChatAttachmentType::File => "file",
            goat2_contracts::ChatAttachmentType::Unknown(ref kind) => {
                return Err(format!("Unsupported attachment type: {kind}"));
            }
        };
        let path = resolver
            .and_then(|resolve| resolve(thread, attachment))
            .filter(|path| !path.as_os_str().is_empty())
            .map(|path| {
                if path.is_absolute() {
                    path
                } else {
                    cwd.join(path)
                }
            });
        let context = if let Some(path) = path {
            if attachment.mime_type.starts_with("image/") {
                let bytes = tokio::fs::read(&path).await.map_err(|error| {
                    format!(
                        "Unable to read attachment '{}' at {}: {error}",
                        attachment.name,
                        path.display()
                    )
                })?;
                images.push(
                    json!({"type":"image", "data":base64(&bytes), "mimeType":attachment.mime_type}),
                );
            }
            format!(
                "[Attached {kind} \"{}\" is saved at: {}]",
                attachment.name,
                path.display()
            )
        } else {
            format!(
                "[Attached {kind} \"{}\" is unavailable: could not resolve a saved path for attachment '{}'.]",
                attachment.name, attachment.id
            )
        };
        if !message.is_empty() {
            message.push_str("\n\n");
        }
        message.push_str(&context);
    }
    Ok((message, images))
}

fn retry_probe(
    shared: Arc<Mutex<Shared>>,
    client: Arc<Client>,
    tx: mpsc::UnboundedSender<EngineEvent>,
    marker: String,
    attempt: u8,
    delay: Duration,
) {
    let deadline = tokio::time::Instant::now() + delay;
    tokio::spawn(async move {
        tokio::time::sleep_until(deadline).await;
        let mut state = shared.lock().await;
        if state.idle_probe.as_deref() != Some(&marker) || state.turn.is_none() {
            return;
        }
        if attempt >= PROBE_ATTEMPTS {
            let process = state.exit("Pi settlement state check failed after retries", &tx);
            drop(state);
            if let Some(process) = process {
                process.lock().await.kill_group();
            }
            return;
        }
        let id = client.next_id();
        state.idle_probe = Some(id.clone());
        state.probe_attempt = attempt + 1;
        let sent = client.conn.send(&json!({"type":"get_state","id":id})).await;
        if sent.is_ok() {
            watch_probe(shared.clone(), client.clone(), tx.clone(), id, attempt + 1);
        } else {
            retry_probe(
                shared.clone(),
                client.clone(),
                tx.clone(),
                id,
                attempt + 1,
                PROBE_RETRY_DELAY,
            );
        }
    });
}

fn watch_probe(
    shared: Arc<Mutex<Shared>>,
    client: Arc<Client>,
    tx: mpsc::UnboundedSender<EngineEvent>,
    id: String,
    attempt: u8,
) {
    let deadline = tokio::time::Instant::now() + PROBE_TIMEOUT;
    tokio::spawn(async move {
        tokio::time::sleep_until(deadline).await;
        let mut state = shared.lock().await;
        if state.idle_probe.as_deref() != Some(&id) || state.turn.is_none() {
            return;
        }
        let marker = client.next_id();
        state.idle_probe = Some(marker.clone());
        retry_probe(
            shared.clone(),
            client.clone(),
            tx.clone(),
            marker,
            attempt,
            PROBE_RETRY_DELAY,
        );
    });
}

async fn start_probe(
    state: &mut Shared,
    shared: Arc<Mutex<Shared>>,
    client: Arc<Client>,
    tx: mpsc::UnboundedSender<EngineEvent>,
) {
    let id = client.next_id();
    state.idle_probe = Some(id.clone());
    state.probe_attempt = 1;
    let sent = client.conn.send(&json!({"type":"get_state","id":id})).await;
    if sent.is_ok() {
        watch_probe(shared, client, tx, id, 1);
    } else {
        retry_probe(shared, client, tx, id, 1, PROBE_RETRY_DELAY);
    }
}
async fn pump(
    mut inbound: mpsc::UnboundedReceiver<Inbound>,
    mut startup: VecDeque<Inbound>,
    shared: Arc<Mutex<Shared>>,
    tx: mpsc::UnboundedSender<EngineEvent>,
    client: Arc<Client>,
) {
    while let Some(msg) = match startup.pop_front() {
        Some(msg) => Some(msg),
        None => inbound.recv().await,
    } {
        match msg {
            Inbound::Closed(reason) => {
                let mut state = shared.lock().await;
                if !state.exited
                    && let Some((key, _)) = state.wake.take()
                {
                    let _ = tx.send(EngineEvent::ContinuationWithdrawn { key });
                }
                state.exit(reason, &tx);
                return;
            }
            Inbound::Record(record) => {
                let mut state = shared.lock().await;
                if state.exited {
                    // Records Pi wrote before it was stopped are not events of this session.
                    continue;
                }
                if record.get("type").and_then(Value::as_str) == Some("response") {
                    let id = record.get("id").and_then(Value::as_str).unwrap_or("");
                    if (state.barriers.contains_key(id) || state.idle_probe.as_deref() == Some(id))
                        && record.get("success").and_then(Value::as_bool) == Some(true)
                        && changed_session(&state, &record["data"])
                    {
                        let process = state.exit(
                            "Pi session file changed; cannot safely resume this session",
                            &tx,
                        );
                        drop(state);
                        if let Some(process) = process {
                            process.lock().await.kill_group();
                        }
                        return;
                    }
                    if let Some(barrier) = state.barriers.remove(id) {
                        let idle = record.get("success").and_then(Value::as_bool) == Some(true)
                            && (state.wake.is_some()
                                || (record.pointer("/data/isStreaming").and_then(Value::as_bool)
                                    == Some(false)
                                    && record
                                        .pointer("/data/isCompacting")
                                        .and_then(Value::as_bool)
                                        != Some(true)
                                    && record
                                        .pointer("/data/pendingMessageCount")
                                        .and_then(Value::as_u64)
                                        .unwrap_or(0)
                                        == 0
                                    && !state.unowned));
                        let _ = barrier.send(idle);
                        continue;
                    }
                    if let Some(pending) = state.pending_prompts.remove(id) {
                        let success = record.get("success").and_then(Value::as_bool) == Some(true);
                        if let Some(input_ids) = state.steer_inputs.remove(id)
                            && let Some(turn_id) = state.turn.clone()
                        {
                            if !success {
                                // An accepted compact steer Pi rejects never ran; a rejected
                                // prompt steer was never accepted (its steer() is Declined).
                                if matches!(pending, PendingPrompt::CompactSteer) {
                                    let _ = tx.send(EngineEvent::SteerUpdated {
                                        turn_id,
                                        input_ids,
                                        status: SteerStatus::Cancelled {
                                            reason: "Pi compact failed.".into(),
                                        },
                                    });
                                }
                            } else if record.pointer("/data/disposition").and_then(Value::as_str)
                                == Some("queued")
                            {
                                state.unread_steers.push_back(input_ids);
                            } else {
                                let _ = tx.send(EngineEvent::SteerUpdated {
                                    turn_id,
                                    input_ids,
                                    status: SteerStatus::Completed,
                                });
                            }
                        }
                        let is_start = matches!(
                            pending,
                            PendingPrompt::Start
                                | PendingPrompt::CompactStart
                                | PendingPrompt::CompactTaken { start: true }
                        );
                        let is_compact = matches!(
                            pending,
                            PendingPrompt::CompactStart
                                | PendingPrompt::CompactSteer
                                | PendingPrompt::CompactTaken { .. }
                        );
                        if is_start
                            && record.pointer("/data/disposition").and_then(Value::as_str)
                                == Some("handled")
                        {
                            state.start_user_pending = false;
                        }
                        if let PendingPrompt::Steer(sender) = pending {
                            // Pi's error text is never passed on (fixed reason).
                            let reason = super::failure::safe(
                                record.get("error").and_then(Value::as_str),
                                "Pi rejected the steer.",
                            );
                            let _ = sender.send(if success {
                                Ok(())
                            } else {
                                Err(reason.to_owned())
                            });
                        }
                        // A failed compact steer only settles that steer (Cancelled above, or
                        // already Completed at compaction_start); the turn continues, as v1
                        // only logs it (adapter.ts:2046-2054). A failed start fails the turn.
                        if !success && is_start && !(is_compact && state.compacting) {
                            if let Some(turn) = state.turn.clone() {
                                // Pi's compact error text is not passed on (fixed reason).
                                let reason = if is_compact {
                                    "Pi compact failed.".to_owned()
                                } else {
                                    super::failure::safe(
                                        record.get("error").and_then(Value::as_str),
                                        "Pi rejected the prompt.",
                                    )
                                };
                                if state.written_compact_steers() {
                                    // Pi may still run a written compact steer: keep the turn
                                    // until Pi answers it; prompt steers awaiting their ack
                                    // answer Unknown.
                                    state.pending_prompts.retain(|_, pending| {
                                        matches!(
                                            pending,
                                            PendingPrompt::CompactSteer
                                                | PendingPrompt::CompactTaken { start: false }
                                        )
                                    });
                                    let kept: HashSet<String> =
                                        state.pending_prompts.keys().cloned().collect();
                                    state.steer_inputs.retain(|id, _| kept.contains(id));
                                    state.deferred_failure = Some(reason);
                                } else {
                                    state.fail_turn(&turn, &reason, &tx);
                                }
                            }
                        } else if let Some(reason) = state.deferred_failure.clone()
                            && !state.written_compact_steers()
                        {
                            if let Some(turn) = state.turn.clone() {
                                state.fail_turn(&turn, &reason, &tx);
                            }
                        } else if state.pending_prompts.is_empty()
                            && !state.abort_pending
                            && state.turn.is_some()
                            && (state.settled.is_some()
                                || ((is_start || is_compact)
                                    && !state.saw_activity
                                    && (state.command_candidate
                                        || record
                                            .pointer("/data/disposition")
                                            .and_then(Value::as_str)
                                            == Some("handled"))))
                        {
                            if state.settled.is_none() {
                                state.settled = Some(json!({"type":"agent_settled"}));
                            }
                            start_probe(&mut state, shared.clone(), client.clone(), tx.clone())
                                .await;
                        }
                        continue;
                    }
                    if state.idle_probe.as_deref() == Some(id) {
                        if record.get("success").and_then(Value::as_bool) != Some(true) {
                            let marker = client.next_id();
                            state.idle_probe = Some(marker.clone());
                            retry_probe(
                                shared.clone(),
                                client.clone(),
                                tx.clone(),
                                marker,
                                state.probe_attempt,
                                PROBE_RETRY_DELAY,
                            );
                            continue;
                        }
                        state.idle_probe = None;
                        if record.get("success").and_then(Value::as_bool) == Some(true)
                            && record.pointer("/data/isStreaming").and_then(Value::as_bool)
                                == Some(false)
                            && record
                                .pointer("/data/isCompacting")
                                .and_then(Value::as_bool)
                                != Some(true)
                            && record
                                .pointer("/data/pendingMessageCount")
                                .and_then(Value::as_u64)
                                .unwrap_or(0)
                                == 0
                            && state.pending_prompts.is_empty()
                            && !state.abort_pending
                            && !state.compacting
                            && let Some(turn) = state.turn.clone()
                        {
                            let settled = state
                                .settled
                                .take()
                                .unwrap_or_else(|| json!({"type":"agent_settled"}));
                            let stats_id = client.next_id();
                            if let Ok(stats) = client
                                .conn
                                .call(
                                    stats_id.clone(),
                                    &json!({"type":"get_session_stats","id":stats_id}),
                                    Duration::from_secs(2),
                                )
                                .await
                                && let Some(event) = state.translator.stats_usage(&stats, &turn)
                            {
                                let _ = tx.send(event);
                            }
                            let events = state.translator.translate(&settled, &turn);
                            state.cancel_unread(&tx);
                            state.turn = None;
                            state.requests.retain(|_, request| request.runless);
                            state.custom.clear();
                            for event in events {
                                let _ = tx.send(event);
                            }
                        }
                        continue;
                    }
                }
                let record_type = record.get("type").and_then(Value::as_str).unwrap_or("");
                let dialog = record_type == "extension_ui_request"
                    && record
                        .get("method")
                        .and_then(Value::as_str)
                        .is_some_and(|method| {
                            matches!(method, "confirm" | "select" | "input" | "editor")
                        });
                if state.turn.is_none() && record_type == "agent_start" && state.wake.is_none() {
                    let key = client.next_id();
                    state.unowned = true;
                    state.wake = Some((key.clone(), vec![record]));
                    let _ = tx.send(EngineEvent::ContinuationRequested {
                        key,
                        text: "Pi background activity".into(),
                    });
                    continue;
                }
                if state.turn.is_none()
                    && state.wake.is_some()
                    && !dialog
                    && record_type != "response"
                    && !record_type.starts_with("t3.")
                {
                    state.wake.as_mut().expect("wake").1.push(record);
                    continue;
                }
                if state.turn.is_none()
                    && record.get("type").and_then(Value::as_str) == Some("extension_ui_request")
                    && record.get("method").and_then(Value::as_str) == Some("setWidget")
                    && let Some(turn) = state.last_turn.clone()
                {
                    for event in state.translator.translate(&record, &turn) {
                        let _ = tx.send(event);
                    }
                    continue;
                }
                let runless = state.turn.is_none() && dialog;
                if let Some(turn) = state
                    .turn
                    .clone()
                    .or_else(|| runless.then(|| "session".into()))
                {
                    if record.get("type").and_then(Value::as_str) == Some("message_start")
                        && record.pointer("/message/role").and_then(Value::as_str) == Some("user")
                    {
                        if state.start_user_pending {
                            state.start_user_pending = false;
                        } else if let Some(input_ids) = state.unread_steers.pop_front() {
                            let _ = tx.send(EngineEvent::SteerUpdated {
                                turn_id: turn.clone(),
                                input_ids,
                                status: SteerStatus::Completed,
                            });
                        }
                    }
                    if record.get("type").and_then(Value::as_str) == Some("agent_start") {
                        state.saw_activity = true;
                        state.idle_probe = None;
                    }
                    if record.get("type").and_then(Value::as_str) == Some("compaction_start") {
                        state.idle_probe = None;
                        state.compacting = true;
                        if record
                            .get("reason")
                            .and_then(Value::as_str)
                            .is_none_or(|reason| reason == "manual")
                        {
                            take_compact(&mut state, &turn, &tx);
                        }
                    }
                    if record.get("type").and_then(Value::as_str) == Some("agent_settled") {
                        state.settled = Some(record);
                        if state.pending_prompts.is_empty() && !state.abort_pending {
                            start_probe(&mut state, shared.clone(), client.clone(), tx.clone())
                                .await;
                        }
                        continue;
                    }
                    if record.get("type").and_then(Value::as_str) == Some("compaction_end") {
                        state.compacting = false;
                        if state.settled.is_some()
                            && state.pending_prompts.is_empty()
                            && !state.abort_pending
                        {
                            start_probe(&mut state, shared.clone(), client.clone(), tx.clone())
                                .await;
                        }
                    }
                    if record.get("type").and_then(Value::as_str) == Some("extension_ui_request")
                        && let (Some(id), Some(method)) = (
                            record.get("id").and_then(Value::as_str),
                            record.get("method").and_then(Value::as_str),
                        )
                        && matches!(method, "select" | "input" | "editor" | "confirm")
                    {
                        if state.requests.contains_key(id) {
                            continue;
                        }
                        if method == "input"
                            && record.get("placeholder").and_then(Value::as_str) == Some("")
                        {
                            let title = record.get("title").and_then(Value::as_str).unwrap_or("");
                            let prefix = state
                                .custom
                                .queues
                                .keys()
                                .filter(|p| title.starts_with(p.as_str()))
                                .max_by_key(|p| p.len())
                                .cloned();
                            if let Some(prefix) = prefix {
                                let answer = state.custom.queues[&prefix]
                                    .front()
                                    .cloned()
                                    .expect("nonempty custom queue");
                                if let Err(error) = client.conn.send(&json!({"type":"extension_ui_response","id":id,"value":answer})).await {
                                    let process = state.exit(error.to_string(), &tx);
                                    drop(state);
                                    if let Some(process) = process {
                                        process.lock().await.kill_group();
                                    }
                                    return;
                                }
                                let queue =
                                    state.custom.queues.get_mut(&prefix).expect("custom queue");
                                queue.pop_front();
                                if queue.is_empty() {
                                    state.custom.queues.remove(&prefix);
                                }
                                state.custom.total -= 1;
                                CUSTOM_TOTAL.fetch_sub(1, Ordering::Relaxed);
                                continue;
                            }
                        }
                        let approval_key = (
                            record
                                .get("title")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned(),
                            record
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned(),
                        );
                        if method == "confirm"
                            && !is_non_cacheable_approval(&approval_key.0, &approval_key.1)
                            && state.approvals.contains(&approval_key)
                        {
                            if let Err(error) = client.conn.send(&json!({"type":"extension_ui_response","id":id,"confirmed":true})).await {
                                let process = state.exit(error.to_string(), &tx);
                                drop(state);
                                if let Some(process) = process {
                                    process.lock().await.kill_group();
                                }
                                return;
                            }
                            continue;
                        }
                        let deadline = record
                            .get("timeout")
                            .and_then(Value::as_f64)
                            .filter(|n| *n != 0.0 && n.is_finite())
                            .and_then(|n| {
                                tokio::time::Instant::now().checked_add(Duration::from_secs_f64(
                                    (n.max(0.0) / 1000.0).min(3153600000.0),
                                ))
                            });
                        let token = client.next_id();
                        let route = state
                            .translator
                            .structured_question(&record)
                            .map(|(_, route)| route);
                        state.requests.insert(
                            id.to_owned(),
                            UiRequest {
                                runless,
                                method: method.to_owned(),
                                approval_key,
                                token: token.clone(),
                                deadline,
                                expiry: None,
                                route,
                            },
                        );
                        if let Some(deadline) = deadline {
                            let shared = shared.clone();
                            let client = client.clone();
                            let tx = tx.clone();
                            let expiry_id = id.to_owned();
                            let task = tokio::spawn(async move {
                                tokio::time::sleep_until(deadline).await;
                                let mut state = shared.lock().await;
                                if state
                                    .requests
                                    .get(&expiry_id)
                                    .is_some_and(|r| r.token == token)
                                {
                                    let _ = client.conn.send(&json!({"type":"extension_ui_response","id":expiry_id,"cancelled":true})).await;
                                    state.requests.remove(&expiry_id);
                                    if let Some(event) = state.translator.close_request(&expiry_id)
                                    {
                                        let _ = tx.send(event);
                                    }
                                }
                            });
                            if let Some(request) = state.requests.get_mut(id) {
                                request.expiry = Some(task.abort_handle());
                            }
                        }
                    }
                    let output = if runless {
                        state.translator.session_request(&record)
                    } else {
                        state.translator.translate(&record, &turn)
                    };
                    for event in output {
                        let event = match event {
                            EngineEvent::RequestOpened {
                                key,
                                item_id,
                                kind,
                                summary,
                                item,
                                ..
                            } if runless => EngineEvent::SessionRequestOpened {
                                key,
                                item_id,
                                kind,
                                summary,
                                item,
                            },
                            other => other,
                        };
                        if matches!(event, EngineEvent::TurnFinished { .. }) {
                            state.cancel_unread(&tx);
                            state.turn = None;
                            state.requests.retain(|_, request| request.runless);
                            state.custom.clear();
                        }
                        let _ = tx.send(event);
                    }
                }
            }
        }
    }
}
pub(super) fn spawn(
    launch: &Launch,
) -> Result<(ChildProcess, Arc<Client>, mpsc::UnboundedReceiver<Inbound>), EngineError> {
    let mut child = ChildProcess::spawn(launch)
        .map_err(|e| EngineError::Unavailable(format!("Pi process could not start: {e}")))?;
    let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
        child.kill_group();
        return Err(EngineError::StartFailed("Pi process has no stdio".into()));
    };
    let (conn, inbound) = Connection::start(stdin, stdout, PiDialect);
    Ok((
        child,
        Arc::new(Client {
            conn,
            next: AtomicU64::new(1),
        }),
        inbound,
    ))
}
/// Collect repeatable `--skill <dir>` launch arguments for Pi / OmO from host-resolved
/// `SessionSkills`, deduplicating against both `skills.skill_dirs` and any `--skill` flags
/// already present in `existing_args` (already normalized by [resolve_launch_args]) while
/// preserving order.
fn collect_pi_skill_args(
    skills: &goat2_engine_api::SessionSkills,
    existing_args: &[String],
) -> Vec<std::ffi::OsString> {
    if existing_args.iter().any(|arg| arg == "--no-skills") {
        return Vec::new();
    }
    let mut canonical_seen: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    while i < existing_args.len() {
        if existing_args[i] == "--skill"
            && let Some(val) = existing_args.get(i + 1)
        {
            if !val.is_empty() {
                let path = PathBuf::from(val);
                let canonical = std::fs::canonicalize(&path).unwrap_or(path);
                if !canonical_seen.iter().any(|existing| existing == &canonical) {
                    canonical_seen.push(canonical);
                }
            }
            i += 2;
            continue;
        }
        i += 1;
    }

    let mut out: Vec<std::ffi::OsString> = Vec::new();
    let mut push_dir = |dir: &std::path::Path, skip_if_covered: bool| {
        if dir.as_os_str().is_empty() || !dir.is_dir() {
            return;
        }
        let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let duplicate = if skip_if_covered {
            canonical_seen
                .iter()
                .any(|existing| canonical == *existing || canonical.starts_with(existing))
        } else {
            canonical_seen.contains(&canonical)
        };
        if !duplicate {
            out.push("--skill".into());
            out.push(dir.as_os_str().to_os_string());
            canonical_seen.push(canonical);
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
    out
}

fn mode_key_is_plan(text: &str) -> bool {
    let key: String = text
        .trim()
        .rsplit(['#', '/'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    key == "plan" || key.starts_with("plan") || key.ends_with("plan") || key.contains("planmode")
}

fn is_plan_mode_option_id(id: &str) -> bool {
    let key: String = id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    matches!(
        key.as_str(),
        "mode" | "interactionmode" | "permissionmode" | "collaborationmode"
    )
}

fn is_plan_engine_config(engine: &goat2_contracts::EngineConfig) -> bool {
    if let Some(mode) = &engine.interaction_mode {
        return !matches!(mode, goat2_contracts::ProviderInteractionMode::Default);
    }
    if matches!(&engine.runtime_mode, RuntimeMode::Unknown(m) if mode_key_is_plan(m)) {
        return true;
    }
    engine.model_selection.options.as_ref().is_some_and(|opts| {
        opts.iter().any(|opt| {
            is_plan_mode_option_id(&opt.id)
                && matches!(
                    &opt.value,
                    ProviderOptionSelectionValue::Text(v) if mode_key_is_plan(v)
                )
        })
    })
}

pub(super) fn base_launch(binary: PathBuf, profile: PiProfile) -> Launch {
    let mut launch = Launch::new(binary).without_host_identity();
    if profile == PiProfile::Omo {
        launch.env_set.extend([
            ("SENPI_RPC_HOST_IDLE_EXIT_MS".into(), "1".into()),
            ("SENPI_RPC_HOST_EMPTY_EXIT_MS".into(), "1".into()),
        ]);
    }
    launch
}
#[async_trait]
impl EngineFactory for PiFactory {
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.start_gated(spec, None).await
    }

    fn send_gate_support(&self) -> bool {
        true
    }

    /// P0-01.8: the session's instructions reach Pi only as `--append-system-prompt` in its
    /// launch arguments (and the first prompt's preamble, [PiSession::start_turn_gated]). The
    /// spawn takes a permit right before it and drops it right after: refused, nothing is
    /// spawned and the start is `NotAllowed(SEND_REFUSED_MEMORY_WITHDRAWN)`. Pi starts only
    /// here (no respawn or restart inside a session). The session keeps the gate.
    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        let args = resolve_launch_args(
            spec.launch().map(|l| l.args.as_slice()).unwrap_or(&[]),
            self.profile.name(),
        )
        .map_err(EngineError::StartFailed)?;
        let binary = spec
            .launch()
            .and_then(|l| l.binary.clone())
            .unwrap_or_else(|| self.binary.clone());
        let mut launch = base_launch(binary, self.profile);
        launch.cwd = Some(PathBuf::from(&spec.engine.cwd));
        if let Some(config) = spec.launch() {
            launch
                .env_set
                .extend(config.env.iter().map(|(k, v)| (k.into(), v.into())));
        }
        if self.profile == PiProfile::Omo {
            launch.env_set.retain(|(name, _)| {
                name != "SENPI_RPC_HOST_IDLE_EXIT_MS" && name != "SENPI_RPC_HOST_EMPTY_EXIT_MS"
            });
            launch.env_set.extend([
                ("SENPI_RPC_HOST_IDLE_EXIT_MS".into(), "1".into()),
                ("SENPI_RPC_HOST_EMPTY_EXIT_MS".into(), "1".into()),
            ]);
        }
        // A caller-provided environment cannot replace this thread's MCP credentials or its
        // turn gates (v1 mcpInjection.ts:30-44 deletes inherited GOAT_* names, the subagent gate
        // included, and sets its own).
        launch.env_set.retain(|(k, _)| {
            let name = k.to_string_lossy();
            !name.starts_with("GOAT_")
                && !name.starts_with("T3CODE_")
                && !goat2_engine_api::process::is_host_runtime_env_key(&name)
                && !name.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE")
        });
        let cache_dir = match &self.cache_dir {
            Some(path) => path.clone(),
            None => PathBuf::from(std::env::var_os("HOME").ok_or_else(|| {
                EngineError::StartFailed("HOME is not set; cannot locate Pi extension cache".into())
            })?)
            .join(".goat2/cache/pi"),
        };
        let ext = extension::materialize_pi_goat_mcp_extension(&cache_dir)
            .map_err(|e| EngineError::StartFailed(format!("Pi extension: {e}")))?;
        let subagent_gate =
            extension::SubagentGate::create(&cache_dir, spec.native_subagent_limit != Some(0))
                .map_err(|e| EngineError::StartFailed(format!("Pi subagent gate: {e}")))?;
        let external_mcp_config =
            extension::ExternalMcpConfigFile::create(&cache_dir, &spec.external_mcp_servers)
                .map_err(|e| EngineError::StartFailed(format!("Pi external MCP config: {e}")))?;
        let redaction_secrets = collect_pi_redaction_secrets(&spec);
        launch
            .env_remove
            .push("GOAT_EXTERNAL_MCP_SERVERS_FILE".into());
        launch.env_remove.push("GOAT_PI_INTERACTION_MODE".into());
        launch.args.extend(["--mode".into(), "rpc".into()]);
        if let Some(reference) = &spec.resume {
            if reference.driver != self.profile.driver() {
                return Err(EngineError::StartFailed(
                    "resume driver does not match Pi profile".into(),
                ));
            }
            launch
                .args
                .extend(["--session".into(), reference.id.clone().into()]);
        }
        let skill_args = collect_pi_skill_args(&spec.skills, &args);
        launch.args.extend(args.into_iter().map(Into::into));
        let has_host_instructions = spec
            .instructions
            .as_ref()
            .and_then(|i| i.append_system_prompt.as_deref())
            .is_some_and(|p| !p.is_empty());
        if let Some(prompt) = spec
            .instructions
            .as_ref()
            .and_then(|i| i.append_system_prompt.as_ref())
            .filter(|p| !p.is_empty())
        {
            launch
                .args
                .extend(["--append-system-prompt".into(), prompt.into()]);
        }
        launch
            .args
            .extend(["--extension".into(), ext.as_os_str().into()]);
        launch.args.extend(skill_args);
        let mode = match spec.engine.runtime_mode {
            RuntimeMode::ApprovalRequired | RuntimeMode::Auto | RuntimeMode::Unknown(_) => {
                "approval-required"
            }
            RuntimeMode::AutoAcceptEdits => "auto-accept-edits",
            RuntimeMode::FullAccess => "full-access",
        };
        launch.env_set.extend(
            spec.skills
                .safe_env()
                .into_iter()
                .map(|(k, v)| (k.into(), v.into())),
        );
        if has_host_instructions {
            launch
                .env_set
                .push(("GOAT_PI_HOST_INSTRUCTIONS".into(), "1".into()));
        }
        launch.env_set.extend([
            ("GOAT_MCP_URL".into(), spec.mcp.url.into()),
            ("GOAT_MCP_BEARER_TOKEN".into(), spec.mcp.bearer_token.into()),
            ("GOAT_PI_PROFILE".into(), self.profile.binary().into()),
            ("GOAT_PI_RUNTIME_MODE".into(), mode.into()),
            ("GOAT_PI_MCP_EXTENSION_PATH".into(), ext.into_os_string()),
            (
                "GOAT_SUBAGENT_GATE".into(),
                subagent_gate.path().as_os_str().to_owned(),
            ),
        ]);
        if is_plan_engine_config(&spec.engine) {
            launch
                .env_set
                .push(("GOAT_PI_INTERACTION_MODE".into(), "plan".into()));
        }
        if let Some(ref external_mcp) = external_mcp_config {
            launch.env_set.push((
                "GOAT_EXTERNAL_MCP_SERVERS_FILE".into(),
                external_mcp.path().as_os_str().to_owned(),
            ));
        }
        let permit = match &gate {
            Some(gate) => Some(gate.acquire().await.map_err(|SendRefused| {
                EngineError::NotAllowed(SEND_REFUSED_MEMORY_WITHDRAWN.into())
            })?),
            None => None,
        };
        // PERF-P1-07: a Pi session gets its own memory-limited scope (probes and text generation
        // share spawn() and stay where the host is).
        launch.memory_limit = goat2_engine_api::agent_memory_limit::MemoryLimit::Own;
        let spawned = spawn(&launch);
        drop(permit);
        let (mut process, client, mut inbound) = spawned?;
        if self.profile == PiProfile::Omo
            && let Err(error) = client
                .call(json!({"type":"prompt","message":"/computer off"}))
                .await
        {
            process.shutdown().await;
            return Err(EngineError::StartFailed(call_reason(&error)));
        }
        let state = match client.call(json!({"type":"get_state"})).await {
            Ok(v) => v,
            Err(e) => {
                process.shutdown().await;
                return Err(EngineError::StartFailed(call_reason(&e)));
            }
        };
        let engine_ref = match state.get("sessionFile").and_then(Value::as_str) {
            Some(path) if !path.is_empty() => path.to_owned(),
            _ => {
                process.shutdown().await;
                return Err(EngineError::StartFailed(
                    "get_state returned no persisted sessionFile".into(),
                ));
            }
        };
        if let Some(reference) = &spec.resume
            && reference.id != engine_ref
        {
            process.shutdown().await;
            return Err(EngineError::StartFailed(
                "Pi resumed a different session file".into(),
            ));
        }
        let mut startup = VecDeque::new();
        while let Ok(event) = inbound.try_recv() {
            match event {
                Inbound::Closed(reason) => {
                    process.shutdown().await;
                    return Err(EngineError::StartFailed(reason));
                }
                event => startup.push_back(event),
            }
        }
        if state.get("isStreaming").and_then(Value::as_bool) == Some(true)
            && !startup.iter().any(|event| matches!(event, Inbound::Record(record) if record.get("type").and_then(Value::as_str) == Some("agent_start")))
        {
            startup.push_front(Inbound::Record(json!({"type":"agent_start"})));
        }
        let baseline_model = state.get("model").and_then(|m| {
            Some((
                m.get("provider")?.as_str()?.to_owned(),
                m.get("id")?.as_str()?.to_owned(),
            ))
        });
        let baseline_thinking = state
            .get("thinkingLevel")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let pgid = process.pid();
        let process = Arc::new(Mutex::new(process));
        let (tx, rx) = mpsc::unbounded_channel();
        let shared = Arc::new(Mutex::new(Shared {
            session_file: engine_ref.clone(),
            turn: None,
            last_turn: None,
            unowned: false,
            wake: None,
            requests: HashMap::new(),
            approvals: HashSet::new(),
            custom: CustomAnswers::default(),
            pending_prompts: HashMap::new(),
            steer_inputs: HashMap::new(),
            unread_steers: VecDeque::new(),
            idle_probe: None,
            probe_attempt: 0,
            exited: false,
            process: process.clone(),
            settled: None,
            saw_activity: false,
            command_candidate: false,
            start_user_pending: false,
            compacting: false,
            deferred_failure: None,
            abort_pending: false,
            barriers: HashMap::new(),
            translator: Translator::new(
                spec.thread_id.clone(),
                engine_ref.clone(),
                self.profile.binary(),
                spec.engine.provider_instance_id.to_string(),
            )
            .with_secrets(redaction_secrets),
        }));
        tokio::spawn(pump(
            inbound,
            startup,
            Arc::clone(&shared),
            tx.clone(),
            Arc::clone(&client),
        ));
        let session = PiSession {
            client,
            process,
            pgid,
            shared,
            events: tx,
            next_turn: AtomicU64::new(1),
            turn_prefix: format!("pi-{}-{}", spec.host_generation, spec.process_generation),
            runtime_mode: spec.engine.runtime_mode,
            preamble: Mutex::new(if spec.resume.is_none() {
                spec.instructions.and_then(|i| i.first_message_preamble)
            } else {
                None
            }),
            gate,
            command_lock: Mutex::new(()),
            baseline_model,
            baseline_thinking,
            service_tier: Mutex::new(None),
            thread_id: spec.thread_id,
            cwd: if std::path::Path::new(&spec.engine.cwd).is_absolute() {
                PathBuf::from(&spec.engine.cwd)
            } else {
                std::env::current_dir()
                    .map_err(|e| EngineError::StartFailed(e.to_string()))?
                    .join(&spec.engine.cwd)
            },
            attachments: self.attachments.clone(),
            _subagent_gate: Some(subagent_gate),
            _external_mcp_config: external_mcp_config,
        };
        Ok(EngineHandle {
            session: Box::new(session),
            events: rx,
            engine_ref: EngineRef {
                driver: self.profile.driver(),
                id: engine_ref,
            },
        })
    }
    /// `pi --session <file>` for Pi on full access only (crate::terminal); OmO's interactive CLI
    /// is not checked.
    fn terminal_resume(
        &self,
        target: &ProviderTarget,
        session: &EngineRef,
        engine: &goat2_contracts::EngineConfig,
    ) -> Result<goat2_engine_api::TerminalLaunch, EngineError> {
        if self.profile != PiProfile::Pi {
            return Err(EngineError::Unsupported("terminal_resume".into()));
        }
        crate::terminal::pi_launch(&self.binary, target, session, engine)
    }
    fn capabilities(&self) -> ProviderCapabilities {
        crate::capabilities::for_driver(&self.profile.driver()).expect("Pi capabilities")
    }
    fn screen_approval_identity(&self) -> bool {
        true
    }
    async fn probe(&self) -> Result<ProviderProbeResult, EngineError> {
        super::probe::probe(&self.binary, self.profile, &Default::default())
            .await
            .map(|(probe, catalog)| self.with_probe_commands(probe, &catalog))
    }

    /// Probe one provider instance with its own binary and environment (the host probes every
    /// instance this way), so a non-default instance's install and sign-in are what it reports.
    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        let (binary, env) = self.probe_launch(target);
        super::probe::probe(&binary, self.profile, &env)
            .await
            .map(|(probe, catalog)| self.with_probe_commands(probe, &catalog))
    }

    async fn generate_text(
        &self,
        target: &ProviderTarget,
        request: goat2_engine_api::TextGenerationRequest,
    ) -> Result<Value, EngineError> {
        super::text_generation::generate(self, target, request).await
    }
}
#[async_trait]
impl EngineSession for PiSession {
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.start_turn_gated(inputs, settings, None).await
    }

    fn send_gate_support(&self) -> bool {
        true
    }

    /// P0-01.8: the prompt that starts a turn goes out under the turn's gate, or without one
    /// under the session's own ([PiSession::gate]: Pi sends the system prompt it was launched
    /// with, `--append-system-prompt`, with every model call a turn makes, and the first prompt
    /// carries the preamble). The permit is taken after the command lock, the configuration and
    /// the idle barrier, never while waiting for the state lock, and held across the prompt's
    /// state change and its write (the writer task writes and flushes it whole). Refused, the
    /// turn is `Declined` with nothing written or changed (a held wake stays held) and no retry;
    /// a stop while it waits declines it. Steers go through the session's gate too
    /// ([Self::steer]), and a continuation writes nothing to Pi.
    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let _guard = self.command_lock.lock().await;
        if mixed_compact(&inputs) {
            return TurnStartResult::Declined {
                reason: "Context compaction must run as a separate turn.".into(),
            };
        }
        let raw_message = inputs
            .iter()
            .map(|i| i.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let compact = compact_command(&inputs);
        let payload = if compact.is_some() {
            Ok((raw_message, Vec::new()))
        } else {
            prompt_payload(
                &inputs,
                &self.thread_id,
                &self.cwd,
                self.attachments.as_ref(),
            )
            .await
        };
        let (mut message, images) = match payload {
            Ok(v) => v,
            Err(reason) => return TurnStartResult::Declined { reason },
        };
        {
            let state = self.shared.lock().await;
            if state.exited {
                return TurnStartResult::Declined {
                    reason: "Pi exited; the session is over".into(),
                };
            }
            if state.unowned && state.wake.is_none() {
                return TurnStartResult::RefusedUnowned {
                    reason: "Pi has unowned native activity".into(),
                };
            }
            if state.turn.is_some() {
                return TurnStartResult::Declined {
                    reason: "Pi turn already active".into(),
                };
            }
        }
        if let Err(error) = self.apply_config(settings).await {
            return TurnStartResult::Declined {
                reason: error.to_string(),
            };
        }
        if let Some(refused) = self.idle_barrier().await {
            return refused;
        }
        let command_candidate = message.trim_start().starts_with('/');
        let mut preamble = self.preamble.lock().await;
        if compact.is_none()
            && let Some(prefix) = preamble.as_ref()
        {
            message = format!("{prefix}\n\n{message}");
        }
        let turn = format!(
            "{}-{}",
            self.turn_prefix,
            self.next_turn.fetch_add(1, Ordering::Relaxed)
        );
        let id = self.client.next_id();
        let gate = gate.or_else(|| self.gate.clone());
        let (permit, mut state) = match self.permitted_state(gate.as_ref()).await {
            Ok(permitted) => permitted,
            Err(reason) => return TurnStartResult::Declined { reason },
        };
        {
            if state.exited {
                return TurnStartResult::Declined {
                    reason: "Pi exited; the session is over".into(),
                };
            }
            if state.unowned && state.wake.is_none() {
                return TurnStartResult::RefusedUnowned {
                    reason: "Pi has unowned native activity".into(),
                };
            }
            let wake = state.wake.take();
            if let Some((key, _)) = &wake {
                state.unowned = false;
                let _ = self
                    .events
                    .send(EngineEvent::ContinuationWithdrawn { key: key.clone() });
            }
            state.translator.start_turn();
            state.turn = Some(turn.clone());
            state.last_turn = Some(turn.clone());
            state.pending_prompts.clear();
            state.pending_prompts.insert(
                id.clone(),
                if compact.is_some() {
                    PendingPrompt::CompactStart
                } else {
                    PendingPrompt::Start
                },
            );
            state.idle_probe = None;
            state.settled = None;
            state.saw_activity = false;
            state.command_candidate = command_candidate;
            state.start_user_pending = compact.is_none() && !command_candidate;
            state.compacting = false;
            state.deferred_failure = None;
            state.abort_pending = false;
            let request = match compact.clone() {
                Some(instructions) => compact_record(&id, instructions),
                None => {
                    json!({"id": id, "type":"prompt","message":message,"images":images,"streamingBehavior":"steer"})
                }
            };
            // The writer holds the permit across the prompt's write and flush.
            let sent = self.client.send_under(&request, permit).await;
            if let Err(error) = sent {
                return TurnStartResult::Unknown {
                    reason: error.to_string(),
                };
            }
            if let Some((_, records)) = wake {
                for record in records {
                    if record.get("type").and_then(Value::as_str) == Some("agent_settled") {
                        state.settled = Some(record);
                    } else {
                        if record.get("type").and_then(Value::as_str) == Some("agent_start") {
                            state.saw_activity = true;
                        }
                        for event in state.translator.translate(&record, &turn) {
                            let _ = self.events.send(event);
                        }
                    }
                }
            }
        }
        drop(state);
        watch_start_ack(self.shared.clone(), self.events.clone(), id);
        if compact.is_none() {
            *preamble = None;
        }
        TurnStartResult::Accepted { turn_id: turn }
    }
    async fn start_continuation(
        &self,
        key: &str,
        _inputs: Vec<EngineInput>,
        _settings: &TurnSettings,
    ) -> TurnStartResult {
        let _guard = self.command_lock.lock().await;
        let mut state = self.shared.lock().await;
        if state.exited
            || state.turn.is_some()
            || state.wake.as_ref().is_none_or(|(held, _)| held != key)
        {
            return TurnStartResult::Declined {
                reason: "continuation no longer available".into(),
            };
        }
        let (_, records) = state.wake.take().expect("held wake");
        let turn = format!(
            "{}-{}",
            self.turn_prefix,
            self.next_turn.fetch_add(1, Ordering::Relaxed)
        );
        state.unowned = false;
        state.translator.start_turn();
        state.turn = Some(turn.clone());
        state.last_turn = Some(turn.clone());
        state.saw_activity = true;
        state.settled = None;
        state.idle_probe = None;
        state.command_candidate = false;
        state.start_user_pending = false;
        state.compacting = false;
        state.deferred_failure = None;
        state.abort_pending = false;
        for record in records {
            if record.get("type").and_then(Value::as_str) == Some("agent_settled") {
                state.settled = Some(record);
            } else {
                for event in state.translator.translate(&record, &turn) {
                    let _ = self.events.send(event);
                }
            }
        }
        if state.settled.is_some() {
            start_probe(
                &mut state,
                self.shared.clone(),
                self.client.clone(),
                self.events.clone(),
            )
            .await;
        }
        TurnStartResult::Accepted { turn_id: turn }
    }
    /// P0-01.8: a steer is a `prompt` (streamingBehavior 'steer'), and Pi sends the system
    /// prompt it was launched with (`--append-system-prompt`) with every model call: a steer
    /// accepted after the agent went idle (before the driver settled the turn) starts a new call
    /// with the session's memory. So it goes out under the session's gate ([PiSession::gate]),
    /// taken like a turn start's (never while waiting for the state lock) and held by the writer
    /// across the write and its flush. Refused (or Pi gone while it waits), the steer is
    /// `Declined` with nothing written or recorded; the host queues the input again as a
    /// followup, and the next turn start restarts a withdrawn session.
    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        let _guard = self.command_lock.lock().await;
        if mixed_compact(&inputs) {
            return SteerResult::Declined {
                reason: "Context compaction must run as a separate turn.".into(),
            };
        }
        let raw_message = inputs
            .iter()
            .map(|i| i.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let compact = compact_command(&inputs);
        let payload = if compact.is_some() {
            Ok((raw_message, Vec::new()))
        } else {
            prompt_payload(
                &inputs,
                &self.thread_id,
                &self.cwd,
                self.attachments.as_ref(),
            )
            .await
        };
        let (message, images) = match payload {
            Ok(v) => v,
            Err(reason) => return SteerResult::Declined { reason },
        };
        let (permit, mut state) = match self.permitted_state(self.gate.as_ref()).await {
            Ok(permitted) => permitted,
            Err(reason) => return SteerResult::Declined { reason },
        };
        if state.exited
            || state.turn.as_deref() != Some(turn_id)
            || state.deferred_failure.is_some()
        {
            return SteerResult::Declined {
                reason: "Pi turn is not active".into(),
            };
        }
        let id = self.client.next_id();
        state.steer_inputs.insert(
            id.clone(),
            inputs.iter().map(|input| input.input_id.clone()).collect(),
        );
        state.idle_probe = None;
        let is_compact = compact.is_some();
        let (ack_tx, ack_rx) = oneshot::channel();
        state.pending_prompts.insert(
            id.clone(),
            if is_compact {
                PendingPrompt::CompactSteer
            } else {
                PendingPrompt::Steer(ack_tx)
            },
        );
        let request = match compact {
            Some(instructions) => compact_record(&id, instructions),
            None => {
                json!({"id":id,"type":"prompt","message":message,"images":images,"streamingBehavior":"steer"})
            }
        };
        let sent = self.client.send_under(&request, permit).await;
        drop(state);
        drop(_guard);
        if let Err(e) = sent {
            finish_uncertain_steer(&self.shared, &self.client, &self.events, &id).await;
            return SteerResult::Unknown {
                reason: e.to_string(),
            };
        }
        // v1 sends a compact steer without waiting (adapter.ts:2946-2962): Pi may open a dialog
        // first that the host cannot answer while steer() is pending. It settles later.
        if is_compact {
            return SteerResult::Accepted;
        }
        wait_steer(
            &self.shared,
            &self.client,
            &self.events,
            &id,
            ack_rx,
            TIMEOUT,
        )
        .await
    }
    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        let _guard = self.command_lock.lock().await;
        {
            let mut state = self.shared.lock().await;
            if state.turn.as_deref() != Some(turn_id) {
                return Err(EngineError::Transport("Pi turn is not active".into()));
            }
            state.translator.interrupt();
            if state.compacting
                || state.pending_prompts.values().any(|pending| {
                    matches!(
                        pending,
                        PendingPrompt::CompactStart
                            | PendingPrompt::CompactSteer
                            | PendingPrompt::CompactTaken { .. }
                    )
                })
            {
                state.cancel_unread(&self.events);
                let events = state
                    .translator
                    .translate(&json!({"type":"agent_settled"}), turn_id);
                for event in events {
                    let _ = self.events.send(event);
                }
                let process = state.exit("Pi stopped during compaction", &self.events);
                drop(state);
                if let Some(process) = process {
                    process.lock().await.kill_group();
                }
                return Ok(());
            }
            state.abort_pending = true;
            state.idle_probe = None;
        }
        if let Err(error) = self.client.call(json!({"type":"abort"})).await {
            self.finish_abort(turn_id, matches!(error, CallError::Remote(_)))
                .await;
            return Err(err(error));
        }
        let cleared = self
            .client
            .call(json!({"type":"clear_queue"}))
            .await
            .map_err(err);
        self.finish_abort(turn_id, false).await;
        cleared.map(|_| ())
    }
    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        let mut shared = self.shared.lock().await;
        if shared.exited {
            return Err(EngineError::Transport(
                "Pi exited; the session is over".into(),
            ));
        }
        let request = shared
            .requests
            .get(key)
            .ok_or_else(|| EngineError::Transport("unknown Pi UI request".into()))?;
        if request
            .deadline
            .is_some_and(|deadline| tokio::time::Instant::now() >= deadline)
        {
            return Err(EngineError::Transport("expired Pi UI request".into()));
        }
        let method = request.method.clone();
        let approval_key = request.approval_key.clone();
        let route = request.route.clone();
        let mut body = json!({"type":"extension_ui_response","id":key});
        if method == "confirm" {
            match answer.outcome {
                RequestOutcome::Accept | RequestOutcome::AcceptForSession => {
                    body["confirmed"] = json!(true)
                }
                RequestOutcome::Decline => body["confirmed"] = json!(false),
                _ => body["cancelled"] = json!(true),
            }
        } else if let Some(value) = answer.text.or_else(|| {
            answer
                .answers
                .and_then(|map| map.get(key).and_then(Value::as_str).map(str::to_owned))
        }) {
            body["value"] = json!(value);
        } else {
            body["cancelled"] = json!(true);
        }
        let mut queued = None;
        if let (Some(route), Some(value)) = (route, body.get("value").and_then(Value::as_str))
            && !value.trim().is_empty()
            && !route.lines.iter().any(|line| line == value)
        {
            if value.encode_utf16().count() > 16384
                || shared.custom.total >= 64
                || shared
                    .custom
                    .queues
                    .get(&route.prefix)
                    .is_some_and(|q| q.len() >= 8)
                || CUSTOM_TOTAL
                    .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                        (n < 256).then_some(n + 1)
                    })
                    .is_err()
            {
                return Err(EngineError::Transport("Too many Pi custom answers".into()));
            }
            queued = Some((route.prefix, value.to_owned()));
            body["value"] = json!(route.sentinel);
        }
        if let Err(error) = self.client.conn.send(&body).await {
            if queued.is_some() {
                CUSTOM_TOTAL.fetch_sub(1, Ordering::Relaxed);
            }
            return Err(err(error));
        }
        if let Some((prefix, value)) = queued {
            shared
                .custom
                .queues
                .entry(prefix)
                .or_default()
                .push_back(value);
            shared.custom.total += 1;
        }
        shared.requests.remove(key);
        if method == "confirm"
            && matches!(answer.outcome, RequestOutcome::AcceptForSession)
            && !is_non_cacheable_approval(&approval_key.0, &approval_key.1)
        {
            shared.approvals.insert(approval_key);
        }
        if let Some(event) = shared.translator.close_request(key) {
            let _ = self.events.send(event);
        }
        Ok(())
    }
    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        let _guard = self.command_lock.lock().await;
        self.apply_config(settings).await
    }
    fn group_rss_bytes(&self) -> Option<u64> {
        group_rss_bytes_of(self.pgid).ok()
    }
    fn uses_os_group_rss(&self) -> bool {
        cfg!(unix)
    }
    fn process_group_id(&self) -> Option<i32> {
        i32::try_from(self.pgid).ok()
    }
    async fn shutdown(&self) {
        let mut state = self.shared.lock().await;
        // After Exited nothing more is emitted (its steers were settled before it).
        if !state.exited {
            if let Some((key, _)) = state.wake.take() {
                let _ = self.events.send(EngineEvent::ContinuationWithdrawn { key });
            }
            // Settle accepted steers first: nothing will run them after shutdown.
            state.cancel_unread(&self.events);
        }
        state.idle_probe = None;
        state.pending_prompts.clear();
        state.requests.clear();
        state.custom.clear();
        drop(state);
        self.client.conn.close_input().await;
        self.process.lock().await.shutdown().await;
    }
}
async fn finish_uncertain_steer(
    shared: &Arc<Mutex<Shared>>,
    client: &Arc<Client>,
    tx: &mpsc::UnboundedSender<EngineEvent>,
    id: &str,
) {
    let mut state = shared.lock().await;
    if state.pending_prompts.remove(id).is_none() {
        return;
    }
    state.steer_inputs.remove(id);
    if state.settled.is_some()
        && state.pending_prompts.is_empty()
        && !state.abort_pending
        && state.turn.is_some()
    {
        start_probe(&mut state, shared.clone(), client.clone(), tx.clone()).await;
    }
}
async fn wait_steer(
    shared: &Arc<Mutex<Shared>>,
    client: &Arc<Client>,
    tx: &mpsc::UnboundedSender<EngineEvent>,
    id: &str,
    mut ack: oneshot::Receiver<Result<(), String>>,
    timeout: Duration,
) -> SteerResult {
    // Prompt steers only; a compact steer answers once written (steer()).
    match tokio::time::timeout(timeout, &mut ack).await {
        Ok(Ok(Ok(()))) => SteerResult::Accepted,
        Ok(Ok(Err(reason))) => SteerResult::Declined { reason },
        _ => {
            finish_uncertain_steer(shared, client, tx, id).await;
            SteerResult::Unknown {
                reason: "Pi did not acknowledge the steer".into(),
            }
        }
    }
}
impl PiSession {
    /// P0-01.8: the state lock, with a permit of `gate` when there is one. The permit is taken
    /// first and never held while waiting for the lock (the pump holds it up to 2 s around a
    /// stats call when a turn settles): a busy lock drops the permit, waits and asks again.
    /// `Err` is the reason to decline with: the gate refused, or Pi's input closed while it
    /// waited. Nothing was written.
    async fn permitted_state(
        &self,
        gate: Option<&Arc<dyn SendGate>>,
    ) -> Result<(Option<SendPermit>, tokio::sync::MutexGuard<'_, Shared>), String> {
        let Some(gate) = gate else {
            return Ok((None, self.shared.lock().await));
        };
        loop {
            let permit = match self.client.conn.permit(gate).await {
                Ok(permit) => permit,
                Err(CallError::SendRefused) => return Err(SEND_REFUSED_MEMORY_WITHDRAWN.into()),
                Err(_) => return Err("Pi exited; the session is over".into()),
            };
            match self.shared.try_lock() {
                Ok(state) => return Ok((Some(permit), state)),
                Err(_) => {
                    drop(permit);
                    drop(self.shared.lock().await);
                }
            }
        }
    }

    /// Pi's state, read behind every earlier native event (the reply is routed through the
    /// pump). None when Pi is idle and the turn may start.
    async fn idle_barrier(&self) -> Option<TurnStartResult> {
        let barrier_id = self.client.next_id();
        let (barrier_tx, barrier_rx) = oneshot::channel();
        {
            let mut state = self.shared.lock().await;
            // Checked with the barrier inserted under the same lock: after Exited nothing is
            // written to Pi and there is nothing to wait for.
            if state.exited {
                return Some(TurnStartResult::Declined {
                    reason: "Pi exited; the session is over".into(),
                });
            }
            state.barriers.insert(barrier_id.clone(), barrier_tx);
        }
        if let Err(error) = self
            .client
            .conn
            .send(&json!({"type":"get_state","id":barrier_id.clone()}))
            .await
        {
            self.shared.lock().await.barriers.remove(&barrier_id);
            return Some(TurnStartResult::Unknown {
                reason: error.to_string(),
            });
        }
        match tokio::time::timeout(TIMEOUT, barrier_rx).await {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => {
                return Some(TurnStartResult::RefusedUnowned {
                    reason: "Pi is not idle".into(),
                });
            }
            _ => {
                let mut state = self.shared.lock().await;
                state.barriers.remove(&barrier_id);
                // No prompt was written: a Pi that exited meanwhile ran nothing of this turn.
                if state.exited {
                    return Some(TurnStartResult::Declined {
                        reason: "Pi exited before the turn started".into(),
                    });
                }
                return Some(TurnStartResult::Unknown {
                    reason: "Pi idle check did not complete".into(),
                });
            }
        }
        None
    }
    async fn finish_abort(&self, turn_id: &str, rejected: bool) {
        let mut state = self.shared.lock().await;
        if state.turn.as_deref() != Some(turn_id) {
            return;
        }
        if rejected {
            state.translator.cancel_interrupt();
        }
        state.abort_pending = false;
        if state.settled.is_some() && state.pending_prompts.is_empty() {
            start_probe(
                &mut state,
                self.shared.clone(),
                self.client.clone(),
                self.events.clone(),
            )
            .await;
        }
    }
    // v1 adapter.ts:2550-2621, match reported model pairs before slug splitting.
    async fn apply_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        if settings.runtime_mode != self.runtime_mode {
            return Err(EngineError::Unsupported(
                "Pi runtime mode changes require a new session".into(),
            ));
        }
        if self.shared.lock().await.exited {
            return Err(EngineError::Transport(
                "Pi exited; the session is over".into(),
            ));
        }
        let slug = &settings.model_selection.model;
        let live = self
            .client
            .call(json!({"type":"get_state"}))
            .await
            .map_err(err)?;
        {
            let mut state = self.shared.lock().await;
            if changed_session(&state, &live) {
                let process = state.exit(
                    "Pi session file changed; cannot safely resume this session",
                    &self.events,
                );
                drop(state);
                if let Some(process) = process {
                    process.lock().await.kill_group();
                }
                return Err(EngineError::Transport(
                    "Pi session file changed; cannot safely resume this session".into(),
                ));
            }
        }
        let selected = if slug == "default" {
            self.baseline_model.clone()
        } else {
            let inventory = self
                .client
                .call(json!({"type":"get_available_models"}))
                .await
                .map_err(err)?;
            let found = inventory
                .get("models")
                .and_then(Value::as_array)
                .and_then(|models| {
                    models.iter().find_map(|m| {
                        let p = m.get("provider")?.as_str()?;
                        let id = m.get("id")?.as_str()?;
                        (format!("{p}/{id}") == *slug).then(|| (p.to_owned(), id.to_owned()))
                    })
                });
            Some(
                found
                    .or_else(|| {
                        slug.split_once('/')
                            .filter(|(a, b)| !a.is_empty() && !b.is_empty())
                            .map(|(a, b)| (a.to_owned(), b.to_owned()))
                    })
                    .ok_or_else(|| {
                        EngineError::Transport(format!(
                            "Pi model '{slug}' must use provider/model format"
                        ))
                    })?,
            )
        };
        let current_model = live
            .get("model")
            .and_then(|m| Some((m.get("provider")?.as_str()?, m.get("id")?.as_str()?)));
        let model_changed = selected
            .as_ref()
            .is_some_and(|(provider, id)| current_model != Some((provider.as_str(), id.as_str())));
        let reported_model = if model_changed && let Some((provider, id)) = selected {
            self.client
                .call(json!({"type":"set_model","provider":provider,"modelId":id}))
                .await
                .map_err(err)?
        } else {
            live["model"].clone()
        };
        self.shared
            .lock()
            .await
            .translator
            .set_model(&reported_model);
        let thinking = settings
            .model_selection
            .options
            .as_ref()
            .and_then(|opts| opts.iter().find(|v| v.id == "thinking"))
            .and_then(|v| match &v.value {
                ProviderOptionSelectionValue::Text(v) => Some(v.clone()),
                _ => None,
            })
            .or_else(|| {
                (slug == "default")
                    .then(|| self.baseline_thinking.clone())
                    .flatten()
            });
        if let Some(level) = thinking
            && ["off", "minimal", "low", "medium", "high", "xhigh", "max"].contains(&level.as_str())
            && (model_changed
                || live.get("thinkingLevel").and_then(Value::as_str) != Some(level.as_str()))
        {
            self.client
                .call(json!({"type":"set_thinking_level","level":level}))
                .await
                .map_err(err)?;
        }
        let tier = settings
            .model_selection
            .options
            .as_ref()
            .and_then(|opts| opts.iter().find(|v| v.id == "serviceTier"))
            .and_then(|v| match &v.value {
                ProviderOptionSelectionValue::Text(v) if v != "default" => Some(v.clone()),
                _ => None,
            });
        let mut applied_tier = self.service_tier.lock().await;
        if tier != *applied_tier {
            let command = format!("/goat-service-tier {}", tier.as_deref().unwrap_or(""));
            let response = self
                .client
                .call(json!({"type":"prompt","message":command.trim_end()}))
                .await
                .map_err(err)?;
            if response
                .get("disposition")
                .and_then(Value::as_str)
                .is_some_and(|v| v != "handled")
            {
                return Err(EngineError::Transport(
                    "Pi extension did not apply the service tier".into(),
                ));
            }
            *applied_tier = tier;
        }
        Ok(())
    }
}

#[cfg(test)]
mod dialog_lifecycle_tests {
    use super::*;

    #[tokio::test]
    async fn failed_settlement_probe_retries_then_finishes() {
        let (session, mut outbound) = test_session();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let (event_tx, mut events) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            event_tx,
            session.client.clone(),
        ));
        in_tx
            .send(Inbound::Record(json!({"type":"agent_settled"})))
            .unwrap();
        let Inbound::Record(first) = outbound.recv().await.unwrap() else {
            panic!("expected probe")
        };
        tokio::time::pause();
        let (barrier_tx, barrier_rx) = oneshot::channel();
        session
            .shared
            .lock()
            .await
            .barriers
            .insert("sync".into(), barrier_tx);
        in_tx
            .send(Inbound::Record(
                json!({"type":"response","id":first["id"],"success":false,"error":"unavailable"}),
            ))
            .unwrap();
        in_tx
            .send(Inbound::Record(
                json!({"type":"response","id":"sync","success":true,"data":{"isStreaming":false}}),
            ))
            .unwrap();
        barrier_rx.await.unwrap();
        tokio::time::advance(PROBE_RETRY_DELAY).await;
        tokio::time::resume();
        let Inbound::Record(retry) = tokio::time::timeout(Duration::from_secs(3), outbound.recv())
            .await
            .expect("retry required")
            .unwrap()
        else {
            panic!("expected retry")
        };
        assert_eq!(retry["type"], "get_state");
        in_tx.send(Inbound::Record(json!({"type":"response","id":retry["id"],"success":true,"data":{"isStreaming":false,"isCompacting":false,"pendingMessageCount":0}}))).unwrap();
        loop {
            match events.recv().await.expect("event") {
                EngineEvent::TurnFinished { .. } => break,
                EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
                _ => {}
            }
        }
        drop(in_tx);
        task.await.unwrap();
        session.shutdown().await;
    }

    #[tokio::test]
    async fn settlement_probe_exhaustion_exits_and_terminates_process() {
        let (session, mut outbound) = test_session();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let (event_tx, mut events) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            event_tx,
            session.client.clone(),
        ));
        in_tx
            .send(Inbound::Record(json!({"type":"agent_settled"})))
            .unwrap();
        for attempt in 0..3 {
            let Inbound::Record(probe) = outbound.recv().await.unwrap() else {
                panic!("expected probe {attempt}")
            };
            tokio::time::pause();
            let (barrier_tx, barrier_rx) = oneshot::channel();
            session
                .shared
                .lock()
                .await
                .barriers
                .insert("sync".into(), barrier_tx);
            in_tx
                .send(Inbound::Record(
                    json!({"type":"response","id":probe["id"],"success":false}),
                ))
                .unwrap();
            in_tx.send(Inbound::Record(json!({"type":"response","id":"sync","success":true,"data":{"isStreaming":false}}))).unwrap();
            barrier_rx.await.unwrap();
            tokio::time::advance(PROBE_RETRY_DELAY).await;
            tokio::time::resume();
        }
        assert!(
            matches!(events.recv().await, Some(EngineEvent::Exited { reason }) if reason.contains("settlement state check failed"))
        );
        assert!(matches!(outbound.recv().await, Some(Inbound::Closed(_))));
        drop(in_tx);
        task.await.unwrap();
        session.shutdown().await;
    }

    #[tokio::test]
    async fn lost_settlement_probe_retries_after_timeout() {
        let (session, mut outbound) = test_session();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let (event_tx, mut events) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            event_tx,
            session.client.clone(),
        ));
        in_tx
            .send(Inbound::Record(json!({"type":"agent_settled"})))
            .unwrap();
        let Inbound::Record(first) = outbound.recv().await.unwrap() else {
            panic!("expected probe")
        };
        tokio::time::pause();
        tokio::time::advance(PROBE_TIMEOUT).await;
        tokio::time::advance(PROBE_RETRY_DELAY).await;
        tokio::time::resume();
        let Inbound::Record(retry) = outbound.recv().await.unwrap() else {
            panic!("expected retry")
        };
        assert_ne!(first["id"], retry["id"]);
        in_tx.send(Inbound::Record(json!({"type":"response","id":retry["id"],"success":true,"data":{"isStreaming":false,"isCompacting":false}}))).unwrap();
        loop {
            match events.recv().await.expect("event") {
                EngineEvent::TurnFinished { .. } => break,
                EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
                _ => {}
            }
        }
        drop(in_tx);
        task.await.unwrap();
        session.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn settlement_probe_send_failure_is_visible() {
        let (session, _) = test_session();
        session.client.conn.close_input().await;
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let (event_tx, mut events) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            event_tx,
            session.client.clone(),
        ));
        in_tx
            .send(Inbound::Record(json!({"type":"agent_settled"})))
            .unwrap();
        assert!(
            matches!(events.recv().await, Some(EngineEvent::Exited { reason }) if reason.contains("settlement state check failed"))
        );
        drop(in_tx);
        task.await.unwrap();
        session.shutdown().await;
    }

    #[tokio::test]
    async fn admission_barrier_rejects_pending_messages() {
        let (session, _) = test_session();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let (event_tx, _) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            event_tx,
            session.client.clone(),
        ));
        let (barrier_tx, barrier_rx) = oneshot::channel();
        session
            .shared
            .lock()
            .await
            .barriers
            .insert("barrier".into(), barrier_tx);
        in_tx.send(Inbound::Record(json!({"type":"response","id":"barrier","success":true,"data":{"isStreaming":false,"isCompacting":false,"pendingMessageCount":1}}))).unwrap();
        assert!(!barrier_rx.await.unwrap());
        drop(in_tx);
        task.await.unwrap();
        session.shutdown().await;
    }

    #[tokio::test]
    async fn busy_probe_waits_and_new_activity_invalidates_retry() {
        for activity in [false, true] {
            let (session, mut outbound) = test_session();
            let (in_tx, in_rx) = mpsc::unbounded_channel();
            let (event_tx, _) = mpsc::unbounded_channel();
            let task = tokio::spawn(pump(
                in_rx,
                VecDeque::new(),
                session.shared.clone(),
                event_tx,
                session.client.clone(),
            ));
            in_tx
                .send(Inbound::Record(json!({"type":"agent_settled"})))
                .unwrap();
            let Inbound::Record(probe) = outbound.recv().await.unwrap() else {
                panic!("expected probe")
            };
            tokio::time::pause();
            let (barrier_tx, barrier_rx) = oneshot::channel();
            session
                .shared
                .lock()
                .await
                .barriers
                .insert("sync".into(), barrier_tx);
            in_tx.send(Inbound::Record(if activity {
                json!({"type":"response","id":probe["id"],"success":false})
            } else {
                json!({"type":"response","id":probe["id"],"success":true,"data":{"isStreaming":true}})
            })).unwrap();
            if activity {
                in_tx
                    .send(Inbound::Record(json!({"type":"agent_start"})))
                    .unwrap();
            }
            in_tx.send(Inbound::Record(json!({"type":"response","id":"sync","success":true,"data":{"isStreaming":false}}))).unwrap();
            barrier_rx.await.unwrap();
            tokio::time::advance(Duration::from_secs(10)).await;
            assert!(session.shared.lock().await.idle_probe.is_none());
            assert!(outbound.try_recv().is_err());
            tokio::time::resume();
            drop(in_tx);
            task.await.unwrap();
            session.shutdown().await;
        }
    }

    fn test_session() -> (PiSession, mpsc::UnboundedReceiver<Inbound>) {
        let (session, outbound, _) = test_session_with_events();
        (session, outbound)
    }

    fn test_session_with_events() -> (
        PiSession,
        mpsc::UnboundedReceiver<Inbound>,
        mpsc::UnboundedReceiver<EngineEvent>,
    ) {
        test_session_with_launch(echo_pi())
    }

    // Run the fixtures directly through Node on PATH, as the SDK helper tests do.
    fn fake_pi(script: &str) -> Launch {
        Launch::new("node")
            .arg("--eval")
            .arg(script)
            .without_host_identity()
    }

    fn echo_pi() -> Launch {
        fake_pi("process.stdin.pipe(process.stdout);")
    }

    fn test_session_with_launch(
        launch: Launch,
    ) -> (
        PiSession,
        mpsc::UnboundedReceiver<Inbound>,
        mpsc::UnboundedReceiver<EngineEvent>,
    ) {
        let (child, client, outbound) = spawn(&launch).unwrap();
        let pgid = child.pid();
        let child = Arc::new(Mutex::new(child));
        let mut translator =
            Translator::new(ThreadId::from("test"), "engine".into(), "pi", "test".into());
        translator.translate(
            &json!({"type":"extension_ui_request","id":"request","method":"select","title":"Pick"}),
            "turn",
        );
        let state = Shared {
            session_file: "/tmp/test".into(),
            turn: Some("turn".into()),
            last_turn: None,
            unowned: false,
            wake: None,
            requests: HashMap::new(),
            approvals: HashSet::new(),
            custom: CustomAnswers::default(),
            pending_prompts: HashMap::new(),
            steer_inputs: HashMap::new(),
            unread_steers: VecDeque::new(),
            idle_probe: None,
            probe_attempt: 0,
            exited: false,
            process: child.clone(),
            settled: None,
            saw_activity: true,
            command_candidate: false,
            start_user_pending: false,
            compacting: false,
            deferred_failure: None,
            abort_pending: false,
            barriers: HashMap::new(),
            translator,
        };
        let (events, events_rx) = mpsc::unbounded_channel();
        (
            PiSession {
                client,
                process: child,
                pgid,
                shared: Arc::new(Mutex::new(state)),
                events,
                next_turn: AtomicU64::new(1),
                turn_prefix: "test".into(),
                runtime_mode: RuntimeMode::FullAccess,
                preamble: Mutex::new(None),
                gate: None,
                command_lock: Mutex::new(()),
                baseline_model: None,
                baseline_thinking: None,
                service_tier: Mutex::new(None),
                thread_id: ThreadId::from("test"),
                cwd: PathBuf::from("/"),
                attachments: None,
                _subagent_gate: None,
                _external_mcp_config: None,
            },
            outbound,
            events_rx,
        )
    }

    /// Waits until the pump has handled every record sent before this call.
    async fn pumped(session: &PiSession, in_tx: &mpsc::UnboundedSender<Inbound>) {
        let (barrier_tx, barrier_rx) = oneshot::channel();
        session
            .shared
            .lock()
            .await
            .barriers
            .insert("pumped".into(), barrier_tx);
        in_tx
            .send(Inbound::Record(
                json!({"type":"response","id":"pumped","success":true,"data":{}}),
            ))
            .unwrap();
        barrier_rx.await.unwrap();
    }

    fn compact_input(id: &str) -> Vec<EngineInput> {
        vec![EngineInput {
            authored_text: None,
            authored_range: None,
            source_range: None,
            native_skills: None,
            kind: goat2_engine_api::EngineInputKind::Compact {
                instructions: String::new(),
            },
            input_id: InputId::from(id),
            text: "/compact".into(),
            attachments: vec![],
        }]
    }

    #[test]
    fn compact_must_not_be_folded_into_a_prompt_batch() {
        let mut batch = compact_input("compact");
        batch.push(EngineInput {
            kind: goat2_engine_api::EngineInputKind::Prompt,
            authored_text: None,
            authored_range: None,
            source_range: None,
            native_skills: None,
            input_id: InputId::from("other"),
            text: "other".into(),
            attachments: vec![],
        });
        assert!(mixed_compact(&batch));
        assert!(!mixed_compact(&batch[..1]));
    }

    // A manual compaction runs as long as the model takes; Pi replies to compact only when it
    // ends, so the start watchdog must stop once Pi has taken the command.
    #[tokio::test(start_paused = true)]
    async fn compact_start_taken_by_pi_survives_long_compaction() {
        let (session, _outbound, mut events) = test_session_with_events();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            session.events.clone(),
            session.client.clone(),
        ));
        session
            .shared
            .lock()
            .await
            .pending_prompts
            .insert("compact".into(), PendingPrompt::CompactStart);
        watch_start_ack(
            session.shared.clone(),
            session.events.clone(),
            "compact".into(),
        );
        in_tx
            .send(Inbound::Record(
                json!({"type":"compaction_start","reason":"manual"}),
            ))
            .unwrap();
        pumped(&session, &in_tx).await;
        tokio::time::advance(TIMEOUT * 3).await;
        tokio::task::yield_now().await;
        while let Ok(event) = events.try_recv() {
            assert!(
                !matches!(event, EngineEvent::Exited { .. }),
                "killed during compaction: {event:?}"
            );
        }
        drop(in_tx);
        task.await.unwrap();
        session.shutdown().await;
    }

    // Pi never starting the compact (only an unrelated auto compaction) still trips the bounded
    // start watchdog.
    #[tokio::test(start_paused = true)]
    async fn compact_start_watchdog_fires_when_pi_never_starts_compacting() {
        let (session, _outbound, mut events) = test_session_with_events();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            session.events.clone(),
            session.client.clone(),
        ));
        session
            .shared
            .lock()
            .await
            .pending_prompts
            .insert("compact".into(), PendingPrompt::CompactStart);
        watch_start_ack(
            session.shared.clone(),
            session.events.clone(),
            "compact".into(),
        );
        in_tx
            .send(Inbound::Record(
                json!({"type":"compaction_start","reason":"auto"}),
            ))
            .unwrap();
        pumped(&session, &in_tx).await;
        tokio::time::advance(TIMEOUT).await;
        tokio::task::yield_now().await;
        let mut exited = false;
        while let Ok(event) = events.try_recv() {
            exited |= matches!(&event, EngineEvent::Exited { reason } if reason.contains("delivery is unknown"));
        }
        assert!(
            exited,
            "watchdog must fire without a manual compaction_start"
        );
        drop(in_tx);
        task.await.unwrap();
        session.shutdown().await;
    }

    // A compact steer is read at the manual compaction_start, and a compact failure Pi reports
    // after that does not fail the turn (v1 adapter.ts:2046-2054 only logs a failed compact
    // steer).
    #[tokio::test]
    async fn compact_steer_read_at_compaction_start_and_later_failure_keeps_turn() {
        let (session, mut outbound, mut events) = test_session_with_events();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            session.events.clone(),
            session.client.clone(),
        ));
        assert_eq!(
            session.steer("turn", compact_input("compact-steer")).await,
            SteerResult::Accepted
        );
        let Some(Inbound::Record(record)) = outbound.recv().await else {
            panic!("compact record")
        };
        assert_eq!(record["type"], "compact");
        in_tx
            .send(Inbound::Record(
                json!({"type":"compaction_start","reason":"manual"}),
            ))
            .unwrap();
        in_tx
            .send(Inbound::Record(
                json!({"type":"compaction_end","reason":"manual","result":null,"errorMessage":"Summarization failed"}),
            ))
            .unwrap();
        in_tx
            .send(Inbound::Record(
                json!({"type":"response","id":record["id"],"command":"compact","success":false,"error":"Summarization failed"}),
            ))
            .unwrap();
        pumped(&session, &in_tx).await;
        let seen = drain(&mut events);
        let updates: Vec<_> = seen
            .iter()
            .filter_map(|event| match event {
                EngineEvent::SteerUpdated {
                    input_ids, status, ..
                } => Some((input_ids.clone(), status.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            updates,
            vec![(vec![InputId::from("compact-steer")], SteerStatus::Completed)]
        );
        assert!(
            !seen.iter().any(|event| matches!(
                event,
                EngineEvent::TurnFinished { .. } | EngineEvent::Exited { .. }
            )),
            "{seen:?}"
        );
        assert!(session.shared.lock().await.turn.is_some());
        drop(in_tx);
        task.await.unwrap();
        session.shutdown().await;
    }

    // A compact steer answers Accepted once written, even with a dialog open (the host cannot
    // answer the dialog while steer() is pending), and an unconfirmed compact never stops Pi; a
    // failed reply settles it Cancelled with a fixed reason (v1 adapter.ts:2946-2962).
    #[tokio::test(start_paused = true)]
    async fn compact_steer_answers_once_written_and_keeps_pi_with_dialog_open() {
        let (session, mut outbound, mut events) = test_session_with_events();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            session.events.clone(),
            session.client.clone(),
        ));
        session
            .shared
            .lock()
            .await
            .requests
            .insert("dialog".into(), request(None));
        let result = session.steer("turn", compact_input("compact-steer")).await;
        assert_eq!(result, SteerResult::Accepted);
        let Some(Inbound::Record(record)) = outbound.recv().await else {
            panic!("compact record")
        };
        assert_eq!(record["type"], "compact");
        tokio::time::advance(TIMEOUT * 4).await;
        tokio::task::yield_now().await;
        in_tx
            .send(Inbound::Record(
                json!({"type":"response","id":record["id"],"command":"compact","success":false,"error":"compact rejected RAW-PI-TEXT"}),
            ))
            .unwrap();
        pumped(&session, &in_tx).await;
        let mut seen = Vec::new();
        while let Ok(event) = events.try_recv() {
            seen.push(event);
        }
        assert!(
            !seen.iter().any(|event| matches!(
                event,
                EngineEvent::Exited { .. } | EngineEvent::TurnFinished { .. }
            )),
            "{seen:?}"
        );
        assert!(
            seen.iter().any(|event| matches!(event, EngineEvent::SteerUpdated { input_ids, status: SteerStatus::Cancelled { reason }, .. } if input_ids == &vec![InputId::from("compact-steer")] && reason == "Pi compact failed.")),
            "{seen:?}"
        );
        assert!(!format!("{seen:?}").contains("RAW-PI-TEXT"));
        drop(in_tx);
        task.await.unwrap();
        session.shutdown().await;
    }

    // An accepted compact steer still unconfirmed when Pi goes away is Cancelled before Exited.
    #[tokio::test(start_paused = true)]
    async fn unconfirmed_compact_steer_is_cancelled_before_exited() {
        let (session, mut outbound, mut events) = test_session_with_events();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            session.events.clone(),
            session.client.clone(),
        ));
        let result = session.steer("turn", compact_input("compact-steer")).await;
        assert_eq!(result, SteerResult::Accepted);
        assert!(matches!(outbound.recv().await, Some(Inbound::Record(_))));
        in_tx.send(Inbound::Closed("Pi exited".into())).unwrap();
        task.await.unwrap();
        assert!(matches!(
            events.try_recv(),
            Ok(EngineEvent::SteerUpdated {
                status: SteerStatus::Cancelled { .. },
                ..
            })
        ));
        assert!(matches!(events.try_recv(), Ok(EngineEvent::Exited { .. })));
        session.shutdown().await;
    }

    fn request(expiry: Option<tokio::task::AbortHandle>) -> UiRequest {
        UiRequest {
            runless: false,
            method: "select".into(),
            approval_key: (String::new(), String::new()),
            token: "token".into(),
            deadline: None,
            expiry,
            route: Some(super::super::dialog::Route {
                lines: vec!["option".into()],
                sentinel: "sentinel".into(),
                prefix: "prefix".into(),
            }),
        }
    }

    #[tokio::test]
    async fn send_failure_keeps_request_and_does_not_queue_custom_answer() {
        let (session, _outbound) = test_session();
        session
            .shared
            .lock()
            .await
            .requests
            .insert("request".into(), request(None));
        session.client.conn.close_input().await;
        let answer = RequestAnswer {
            outcome: RequestOutcome::Answered,
            text: Some("custom".into()),
            answers: None,
        };
        assert!(session.answer_request("request", answer).await.is_err());
        let state = session.shared.lock().await;
        assert!(state.requests.contains_key("request"));
        assert_eq!(state.custom.total, 0);
        assert!(state.custom.queues.is_empty());
        drop(state);
        session.shutdown().await;
    }

    #[tokio::test]
    async fn successful_answer_cancels_positive_expiry_task() {
        let (session, mut outbound) = test_session();
        let timer = tokio::spawn(async { tokio::time::sleep(Duration::from_secs(60)).await });
        session
            .shared
            .lock()
            .await
            .requests
            .insert("request".into(), request(Some(timer.abort_handle())));
        session
            .answer_request(
                "request",
                RequestAnswer {
                    outcome: RequestOutcome::Answered,
                    text: Some("option".into()),
                    answers: None,
                },
            )
            .await
            .unwrap();
        assert!(timer.await.unwrap_err().is_cancelled());
        let Inbound::Record(response) = outbound.recv().await.unwrap() else {
            panic!("expected response")
        };
        assert_eq!(
            response,
            json!({"type":"extension_ui_response","id":"request","value":"option"})
        );
        assert!(session.shared.lock().await.requests.is_empty());
        session.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn positive_deadline_closes_request_and_sends_cancellation() {
        let (session, mut outbound) = test_session();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let (event_tx, mut events) = mpsc::unbounded_channel();
        let pump_task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            event_tx,
            session.client.clone(),
        ));
        in_tx.send(Inbound::Record(json!({"type":"extension_ui_request","id":"expiring","method":"input","title":"Question","timeout":1000}))).unwrap();
        assert!(matches!(
            events.recv().await,
            Some(EngineEvent::RequestOpened { .. })
        ));
        tokio::time::advance(Duration::from_millis(999)).await;
        assert!(
            session
                .shared
                .lock()
                .await
                .requests
                .contains_key("expiring")
        );
        tokio::time::advance(Duration::from_millis(1)).await;
        assert!(
            matches!(events.recv().await, Some(EngineEvent::RequestClosed { key }) if key == "expiring")
        );
        let Inbound::Record(response) = outbound.recv().await.unwrap() else {
            panic!("expected cancellation")
        };
        assert_eq!(
            response,
            json!({"type":"extension_ui_response","id":"expiring","cancelled":true})
        );
        assert!(
            session
                .answer_request(
                    "expiring",
                    RequestAnswer {
                        outcome: RequestOutcome::Answered,
                        text: Some("late".into()),
                        answers: None
                    }
                )
                .await
                .is_err()
        );
        drop(in_tx);
        pump_task.await.unwrap();
        session.shutdown().await;
    }

    #[tokio::test]
    async fn uncertain_steer_releases_settlement_after_idle_probe() {
        let launch = echo_pi();
        let (child, client, mut outbound) = spawn(&launch).unwrap();
        let child = Arc::new(Mutex::new(child));
        let (probe_tx, _) = mpsc::unbounded_channel();
        let (ack_tx, ack_rx) = oneshot::channel();
        let shared = Arc::new(Mutex::new(Shared {
            session_file: "/tmp/test".into(),
            turn: Some("turn".into()),
            last_turn: None,
            unowned: false,
            wake: None,
            requests: HashMap::new(),
            approvals: HashSet::new(),
            custom: CustomAnswers::default(),
            pending_prompts: HashMap::from([("steer".into(), PendingPrompt::Steer(ack_tx))]),
            steer_inputs: HashMap::new(),
            unread_steers: VecDeque::new(),
            idle_probe: None,
            probe_attempt: 0,
            exited: false,
            process: child.clone(),
            settled: Some(json!({"type":"agent_settled"})),
            saw_activity: true,
            command_candidate: false,
            start_user_pending: false,
            compacting: false,
            deferred_failure: None,
            abort_pending: false,
            barriers: HashMap::new(),
            translator: Translator::new(
                ThreadId::from("test"),
                "engine".into(),
                "pi",
                "test".into(),
            ),
        }));
        let outcome =
            wait_steer(&shared, &client, &probe_tx, "steer", ack_rx, Duration::ZERO).await;
        assert!(matches!(outcome, SteerResult::Unknown { .. }));
        let Inbound::Record(probe) = outbound.recv().await.unwrap() else {
            panic!("expected idle probe")
        };
        assert_eq!(probe["type"], "get_state");
        assert!(shared.lock().await.pending_prompts.is_empty());
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let (event_tx, mut events) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            shared.clone(),
            event_tx,
            client.clone(),
        ));
        in_tx
            .send(Inbound::Record(
                json!({"type":"response","id":"steer","success":true}),
            ))
            .unwrap();
        in_tx.send(Inbound::Record(json!({"type":"response","id":probe["id"],"success":true,"data":{"isStreaming":false,"isCompacting":false}}))).unwrap();
        assert!(matches!(
            events.recv().await,
            Some(EngineEvent::TurnFinished {
                outcome: goat2_engine_api::TurnOutcome::Done,
                ..
            })
        ));
        assert!(shared.lock().await.turn.is_none());
        drop(in_tx);
        task.await.unwrap();
        client.conn.close_input().await;
        child.lock().await.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn missing_start_ack_exits_after_bounded_wait() {
        let (session, _inbound) = test_session();
        let (tx, mut rx) = mpsc::unbounded_channel();
        session
            .shared
            .lock()
            .await
            .pending_prompts
            .insert("start".into(), PendingPrompt::Start);
        watch_start_ack(session.shared.clone(), tx, "start".into());
        tokio::time::advance(TIMEOUT).await;
        tokio::task::yield_now().await;
        assert!(
            matches!(rx.try_recv(), Ok(EngineEvent::Exited { reason }) if reason.contains("delivery is unknown"))
        );
        session.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn start_ack_watch_preserves_open_dialog_and_ignores_late_timer_after_ack() {
        let (session, _inbound) = test_session();
        let (tx, mut rx) = mpsc::unbounded_channel();
        {
            let mut state = session.shared.lock().await;
            state
                .pending_prompts
                .insert("start".into(), PendingPrompt::Start);
            state.requests.insert(
                "dialog".into(),
                UiRequest {
                    runless: false,
                    method: "input".into(),
                    approval_key: (String::new(), String::new()),
                    token: "token".into(),
                    deadline: None,
                    expiry: None,
                    route: None,
                },
            );
        }
        watch_start_ack(session.shared.clone(), tx, "start".into());
        tokio::time::advance(TIMEOUT).await;
        tokio::task::yield_now().await;
        assert!(rx.try_recv().is_err());
        {
            let mut state = session.shared.lock().await;
            state.requests.clear();
            state.pending_prompts.remove("start");
        }
        tokio::time::advance(TIMEOUT).await;
        tokio::task::yield_now().await;
        assert!(rx.try_recv().is_err());
        session.shutdown().await;
    }

    fn settled_before_end(events: &[EngineEvent], input: &str) -> bool {
        let settled = events.iter().position(|event| matches!(event, EngineEvent::SteerUpdated { input_ids, .. } if input_ids == &vec![InputId::from(input)]));
        let end = events.iter().position(|event| {
            matches!(
                event,
                EngineEvent::TurnFinished { .. } | EngineEvent::Exited { .. }
            )
        });
        matches!((settled, end), (Some(s), Some(e)) if s < e)
    }

    fn drain(events: &mut mpsc::UnboundedReceiver<EngineEvent>) -> Vec<EngineEvent> {
        let mut seen = Vec::new();
        while let Ok(event) = events.try_recv() {
            seen.push(event);
        }
        seen
    }

    // Interrupt during an unconfirmed compact stops Pi; the accepted steer is settled first.
    #[tokio::test]
    async fn interrupt_settles_an_accepted_compact_steer_before_exit() {
        let (session, _outbound, mut events) = test_session_with_events();
        assert_eq!(
            session.steer("turn", compact_input("compact-steer")).await,
            SteerResult::Accepted
        );
        session.interrupt("turn").await.unwrap();
        let seen = drain(&mut events);
        assert!(settled_before_end(&seen, "compact-steer"), "{seen:?}");
        session.shutdown().await;
    }

    // The start watchdog stops Pi; an accepted compact steer is settled before Exited.
    #[tokio::test]
    async fn start_watchdog_settles_an_accepted_compact_steer_before_exit() {
        let (session, mut outbound, mut events) = test_session_with_events();
        wait_for_echo_pi(&session, &mut outbound).await;
        session
            .shared
            .lock()
            .await
            .pending_prompts
            .insert("start".into(), PendingPrompt::Start);
        assert_eq!(
            session.steer("turn", compact_input("compact-steer")).await,
            SteerResult::Accepted
        );
        tokio::time::pause();
        watch_start_ack(
            session.shared.clone(),
            session.events.clone(),
            "start".into(),
        );
        advance_start_watchdog().await;
        tokio::time::resume();
        let seen = drain(&mut events);
        assert!(settled_before_end(&seen, "compact-steer"), "{seen:?}");
        assert!(matches!(seen.last(), Some(EngineEvent::Exited { .. })));
        session.shutdown().await;
    }

    // A changed session file stops Pi; an accepted compact steer is settled before Exited.
    #[tokio::test]
    async fn changed_session_settles_an_accepted_compact_steer_before_exit() {
        let (session, _outbound, mut events) = test_session_with_events();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            session.events.clone(),
            session.client.clone(),
        ));
        assert_eq!(
            session.steer("turn", compact_input("compact-steer")).await,
            SteerResult::Accepted
        );
        let (barrier_tx, _barrier_rx) = oneshot::channel();
        session
            .shared
            .lock()
            .await
            .barriers
            .insert("barrier".into(), barrier_tx);
        in_tx
            .send(Inbound::Record(
                json!({"type":"response","id":"barrier","success":true,"data":{"sessionFile":"/tmp/other"}}),
            ))
            .unwrap();
        task.await.unwrap();
        let seen = drain(&mut events);
        assert!(settled_before_end(&seen, "compact-steer"), "{seen:?}");
        session.shutdown().await;
    }

    // A session-file change found by a config check stops Pi; the accepted compact steer is
    // settled before Exited.
    #[tokio::test]
    async fn config_check_settles_an_accepted_compact_steer_before_exit() {
        let (session, mut outbound, mut events) = test_session_with_launch(fake_pi(
            r#"
            const { createInterface } = require('node:readline');
            const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
            lines.on('line', (line) => {
                const request = JSON.parse(line);
                if (request.type === 'get_state') {
                    console.log(JSON.stringify({
                        type: 'response',
                        id: request.id,
                        success: true,
                        data: { sessionFile: '/tmp/other' },
                    }));
                }
            });
            console.log(JSON.stringify({ type: 'test_ready' }));
            "#,
        ));
        wait_for_fake_pi(&mut outbound).await;
        assert_eq!(
            session.steer("turn", compact_input("compact-steer")).await,
            SteerResult::Accepted
        );
        let settings = TurnSettings::new(
            goat2_contracts::ModelSelection {
                instance_id: goat2_contracts::ProviderInstanceId::from("pi"),
                model: "default".into(),
                options: None,
            },
            RuntimeMode::FullAccess,
        );
        assert!(matches!(
            session.set_config(&settings).await,
            Err(EngineError::Transport(reason)) if reason.contains("Pi session file changed")
        ));
        let seen = drain(&mut events);
        assert!(settled_before_end(&seen, "compact-steer"), "{seen:?}");
        session.shutdown().await;
    }

    // Shutdown settles an accepted compact steer (nothing will run it any more).
    #[tokio::test]
    async fn shutdown_settles_an_accepted_compact_steer() {
        let (session, _outbound, mut events) = test_session_with_events();
        assert_eq!(
            session.steer("turn", compact_input("compact-steer")).await,
            SteerResult::Accepted
        );
        session.shutdown().await;
        let seen = drain(&mut events);
        assert!(
            seen.iter().any(|event| matches!(
                event,
                EngineEvent::SteerUpdated {
                    status: SteerStatus::Cancelled { .. },
                    ..
                }
            )),
            "{seen:?}"
        );
    }

    // A start Pi rejects after a compact steer was written keeps the turn open until that
    // compact is answered: Pi may still run it, so it is settled from Pi's answer, then the turn
    // fails (a Cancelled here would let the host run the compact twice).
    #[tokio::test]
    async fn start_rejection_waits_for_a_written_compact_steer() {
        for compact_ok in [true, false] {
            let (session, mut outbound, mut events) = test_session_with_events();
            let (in_tx, in_rx) = mpsc::unbounded_channel();
            let task = tokio::spawn(pump(
                in_rx,
                VecDeque::new(),
                session.shared.clone(),
                session.events.clone(),
                session.client.clone(),
            ));
            session
                .shared
                .lock()
                .await
                .pending_prompts
                .insert("start".into(), PendingPrompt::Start);
            assert_eq!(
                session.steer("turn", compact_input("compact-steer")).await,
                SteerResult::Accepted
            );
            let Some(Inbound::Record(record)) = outbound.recv().await else {
                panic!("compact record")
            };
            in_tx
                .send(Inbound::Record(
                    json!({"type":"response","id":"start","success":false,"error":"no model"}),
                ))
                .unwrap();
            pumped(&session, &in_tx).await;
            let early = drain(&mut events);
            assert!(
                !early.iter().any(|event| matches!(
                    event,
                    EngineEvent::SteerUpdated { .. } | EngineEvent::TurnFinished { .. }
                )),
                "{early:?}"
            );
            assert!(matches!(
                session.steer("turn", input_text("late")).await,
                SteerResult::Declined { .. }
            ));
            in_tx
                .send(Inbound::Record(
                    json!({"type":"response","id":record["id"],"command":"compact","success":compact_ok}),
                ))
                .unwrap();
            pumped(&session, &in_tx).await;
            let seen = drain(&mut events);
            assert!(
                seen.iter().any(|event| matches!(event, EngineEvent::SteerUpdated { status, .. } if compact_ok == matches!(status, SteerStatus::Completed))),
                "{seen:?}"
            );
            assert!(settled_before_end(&seen, "compact-steer"), "{seen:?}");
            assert!(
                matches!(
                    seen.last(),
                    Some(EngineEvent::TurnFinished {
                        outcome: goat2_engine_api::TurnOutcome::Failed { .. },
                        ..
                    })
                ),
                "{seen:?}"
            );
            drop(in_tx);
            task.await.unwrap();
            session.shutdown().await;
        }
    }

    fn input_text(text: &str) -> Vec<EngineInput> {
        vec![EngineInput {
            authored_text: None,
            authored_range: None,
            source_range: None,
            native_skills: None,
            kind: goat2_engine_api::EngineInputKind::Prompt,
            input_id: InputId::from("late"),
            text: text.into(),
            attachments: vec![],
        }]
    }

    // Once Exited is sent (here by the start watchdog, while the kill is still pending), a steer
    // is declined without writing to Pi and nothing is emitted after Exited.
    #[tokio::test]
    async fn steer_after_exited_declines_and_nothing_follows_exited() {
        let (session, mut outbound, mut events) = test_session_with_events();
        wait_for_echo_pi(&session, &mut outbound).await;
        session
            .shared
            .lock()
            .await
            .pending_prompts
            .insert("start".into(), PendingPrompt::Start);
        let process = session.process.clone();
        let held = process.lock().await;
        tokio::time::pause();
        watch_start_ack(
            session.shared.clone(),
            session.events.clone(),
            "start".into(),
        );
        advance_start_watchdog().await;
        assert!(matches!(events.try_recv(), Ok(EngineEvent::Exited { .. })));
        tokio::time::resume();
        assert!(matches!(
            session.steer("turn", compact_input("compact-steer")).await,
            SteerResult::Declined { .. }
        ));
        drop(held);
        session.shutdown().await;
        let after = drain(&mut events);
        assert!(after.is_empty(), "events after Exited: {after:?}");
    }

    // Records Pi had already written when the start watchdog stopped it are not turned into
    // events after Exited, and the later stream close sends no second Exited.
    #[tokio::test]
    async fn buffered_records_after_a_kill_emit_nothing_after_exited() {
        let (session, mut outbound, mut events) = test_session_with_events();
        wait_for_echo_pi(&session, &mut outbound).await;
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            session.events.clone(),
            session.client.clone(),
        ));
        session
            .shared
            .lock()
            .await
            .pending_prompts
            .insert("start".into(), PendingPrompt::Start);
        tokio::time::pause();
        watch_start_ack(
            session.shared.clone(),
            session.events.clone(),
            "start".into(),
        );
        advance_start_watchdog().await;
        assert!(matches!(events.try_recv(), Ok(EngineEvent::Exited { .. })));
        tokio::time::resume();
        for record in [
            json!({"type":"message_start","message":{"role":"assistant"}}),
            json!({"type":"extension_ui_request","id":"late-dialog","method":"confirm","title":"Late"}),
            json!({"type":"agent_settled"}),
        ] {
            in_tx.send(Inbound::Record(record)).unwrap();
        }
        in_tx.send(Inbound::Closed("Pi exited".into())).unwrap();
        task.await.unwrap();
        let after = drain(&mut events);
        assert!(after.is_empty(), "events after Exited: {after:?}");
        session.shutdown().await;
    }

    /// A stand-in Pi that never reads stdin or exits by itself: its output closes only when it
    /// is killed.
    fn idle_pi() -> Launch {
        fake_pi(
            r#"
            setInterval(() => {}, 60_000);
            console.log(JSON.stringify({ type: 'test_ready' }));
            "#,
        )
    }

    async fn wait_for_fake_pi(outbound: &mut mpsc::UnboundedReceiver<Inbound>) {
        let ready = tokio::time::timeout(Duration::from_secs(10), outbound.recv())
            .await
            .expect("fake Pi did not start");
        assert!(
            matches!(ready, Some(Inbound::Record(record)) if record["type"] == "test_ready"),
            "expected a ready record from fake Pi"
        );
    }

    async fn wait_for_echo_pi(
        session: &PiSession,
        outbound: &mut mpsc::UnboundedReceiver<Inbound>,
    ) {
        session
            .client
            .conn
            .send(&json!({"type":"test_ready"}))
            .await
            .unwrap();
        wait_for_fake_pi(outbound).await;
    }

    async fn advance_start_watchdog() {
        // A clock paused after runtime startup can land between Tokio's millisecond ticks.
        // Advance past the rounded deadline explicitly since Windows pipe reads can block
        // the paused clock's auto-advance.
        tokio::time::advance(TIMEOUT + Duration::from_millis(1)).await;
        tokio::task::yield_now().await;
    }

    async fn killed(outbound: &mut mpsc::UnboundedReceiver<Inbound>) -> bool {
        // The timer only turns "never killed" into a failure; a kill closes the output at once.
        loop {
            match tokio::time::timeout(Duration::from_secs(5), outbound.recv()).await {
                Ok(Some(Inbound::Closed(_))) | Ok(None) => return true,
                Ok(Some(Inbound::Record(_))) => continue,
                Err(_) => return false,
            }
        }
    }

    // Pi exiting while start waits on its idle check (no prompt written yet) declines the start.
    #[tokio::test]
    async fn exit_during_idle_check_declines_start() {
        let (session, _outbound, _events) = test_session_with_events();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(pump(
            in_rx,
            VecDeque::new(),
            session.shared.clone(),
            session.events.clone(),
            session.client.clone(),
        ));
        let check = session.idle_barrier();
        tokio::pin!(check);
        tokio::select! {
            result = &mut check => panic!("idle check answered early: {result:?}"),
            _ = async {
                while session.shared.lock().await.barriers.is_empty() {
                    tokio::task::yield_now().await;
                }
            } => {}
        }
        in_tx.send(Inbound::Closed("Pi exited".into())).unwrap();
        let result = check.await;
        assert!(
            matches!(result, Some(TurnStartResult::Declined { .. })),
            "{result:?}"
        );
        task.await.unwrap();
        session.shutdown().await;
    }

    // An idle check started after Exited declines at once without writing to Pi.
    #[tokio::test(start_paused = true)]
    async fn idle_check_after_exit_declines_without_writing() {
        let (session, mut outbound, _events) = test_session_with_events();
        session
            .shared
            .lock()
            .await
            .exit("Pi exited", &session.events);
        let started = tokio::time::Instant::now();
        let result = session.idle_barrier().await;
        assert!(
            matches!(result, Some(TurnStartResult::Declined { .. })),
            "{result:?}"
        );
        assert_eq!(
            started.elapsed(),
            Duration::ZERO,
            "waited for the idle check"
        );
        assert!(outbound.try_recv().is_err(), "wrote to Pi after Exited");
        session.shutdown().await;
    }

    // A failed write of a cached answer stops Pi like every other exit path.
    #[tokio::test]
    async fn pump_write_failure_stops_pi() {
        for cached in ["custom", "approval"] {
            let (session, mut outbound, mut events) = test_session_with_launch(idle_pi());
            wait_for_fake_pi(&mut outbound).await;
            {
                let mut state = session.shared.lock().await;
                if cached == "custom" {
                    state
                        .custom
                        .queues
                        .insert("Pick".into(), VecDeque::from(["answer".to_owned()]));
                    state.custom.total = 1;
                    CUSTOM_TOTAL.fetch_add(1, Ordering::Relaxed);
                } else {
                    state.approvals.insert(("Allow".into(), "run".into()));
                }
            }
            session.client.conn.close_input().await;
            let (in_tx, in_rx) = mpsc::unbounded_channel();
            let task = tokio::spawn(pump(
                in_rx,
                VecDeque::new(),
                session.shared.clone(),
                session.events.clone(),
                session.client.clone(),
            ));
            in_tx
                .send(Inbound::Record(if cached == "custom" {
                    json!({"type":"extension_ui_request","id":"q","method":"input","title":"Pick one","placeholder":""})
                } else {
                    json!({"type":"extension_ui_request","id":"q","method":"confirm","title":"Allow","message":"run"})
                }))
                .unwrap();
            task.await.unwrap();
            assert!(matches!(
                drain(&mut events).last(),
                Some(EngineEvent::Exited { .. })
            ));
            assert!(killed(&mut outbound).await, "{cached}: Pi was not stopped");
            session.shutdown().await;
        }
    }

    #[test]
    fn pi_and_omo_factories_report_screen_approval_identity() {
        let pi = PiFactory::for_driver(EngineDriver::Pi).expect("Pi factory");
        let omo = PiFactory::for_driver(EngineDriver::Omo).expect("OmO factory");
        assert!(pi.screen_approval_identity());
        assert!(omo.screen_approval_identity());
    }

    #[test]
    fn screen_and_goat_call_approvals_are_never_session_cached() {
        for (title, message) in [
            ("Allow Screen tool?", "Tool: goat.goat_screen_run"),
            ("Allow Screen tool?", "Tool: goat.goat_call (screen.run)"),
            ("Allow mcp__goat__goat_screen_run?", "{}"),
            ("Allow mcp__goat__goat_call?", "{}"),
            ("Allow custom?", "Tool: goat.goat_screen_run"),
            ("Allow custom?", "path: screen.run"),
            ("Allow custom?", "Tool: goat.goat_call (thread.send)"),
        ] {
            assert!(
                is_non_cacheable_approval(title, message),
                "must not cache ({title:?}, {message:?})"
            );
        }
        for (title, message) in [
            ("Allow bash?", "{\"command\":\"ls\"}"),
            ("Allow edit?", "{\"path\":\"src/main.rs\"}"),
            (
                "Allow mcp__goat__goat_thread_send?",
                "{\"threadId\":\"t1\"}",
            ),
        ] {
            assert!(
                !is_non_cacheable_approval(title, message),
                "ordinary confirm should stay cacheable ({title:?}, {message:?})"
            );
        }
    }

    #[tokio::test]
    async fn accept_for_session_does_not_cache_screen_or_goat_call_confirm() {
        let (session, _outbound, _events) = test_session_with_events();
        let screen_key = (
            "Allow Screen tool?".to_owned(),
            "Tool: goat.goat_screen_run".to_owned(),
        );
        let bash_key = ("Allow bash?".to_owned(), "{\"command\":\"ls\"}".to_owned());
        {
            let mut state = session.shared.lock().await;
            state.requests.insert(
                "req-screen".into(),
                UiRequest {
                    runless: false,
                    method: "confirm".into(),
                    approval_key: screen_key.clone(),
                    token: "tok-1".into(),
                    deadline: None,
                    expiry: None,
                    route: None,
                },
            );
            state.requests.insert(
                "req-bash".into(),
                UiRequest {
                    runless: false,
                    method: "confirm".into(),
                    approval_key: bash_key.clone(),
                    token: "tok-2".into(),
                    deadline: None,
                    expiry: None,
                    route: None,
                },
            );
        }
        let accept_session = RequestAnswer {
            outcome: RequestOutcome::AcceptForSession,
            text: None,
            answers: None,
        };
        session
            .answer_request("req-screen", accept_session.clone())
            .await
            .unwrap();
        session
            .answer_request("req-bash", accept_session)
            .await
            .unwrap();
        let state = session.shared.lock().await;
        assert!(
            !state.approvals.contains(&screen_key),
            "screen confirm must never enter session approval cache"
        );
        assert!(
            state.approvals.contains(&bash_key),
            "ordinary bash confirm should still enter session approval cache"
        );
        drop(state);
        session.shutdown().await;
    }

    #[test]
    fn collect_pi_skill_args_emits_deduped_ordered_skill_flags() {
        let root = std::env::temp_dir().join(format!(
            "pi-skill-args-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let builtin_dir = root.join("builtin-skills");
        let sc_dir = builtin_dir.join("screen-code");
        let user_dir = root.join("user-skills");
        let already_passed_dir = root.join("already-passed");
        let standalone_browser_dir = root.join("standalone-browser");
        let missing_dir = root.join("missing-skills");
        std::fs::create_dir_all(&sc_dir).unwrap();
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::create_dir_all(&already_passed_dir).unwrap();
        std::fs::create_dir_all(&standalone_browser_dir).unwrap();
        let sc_path = sc_dir.join("SKILL.md");
        let browser_path = standalone_browser_dir.join("SKILL.md");
        std::fs::write(&sc_path, "# screen-code").unwrap();
        std::fs::write(&browser_path, "# browser").unwrap();

        let skills = goat2_engine_api::SessionSkills {
            skill_dirs: vec![
                PathBuf::new(),
                builtin_dir.clone(),
                missing_dir,
                already_passed_dir.clone(),
                builtin_dir.clone(),
                user_dir.clone(),
            ],
            screen_code_skill_path: Some(sc_path),
            browser_skill_path: Some(browser_path),
            ..Default::default()
        };
        let existing_args =
            resolve_launch_args(&[format!("--skill={}", already_passed_dir.display())], "Pi")
                .unwrap();

        let emitted: Vec<String> = collect_pi_skill_args(&skills, &existing_args)
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            emitted,
            vec![
                "--skill".to_string(),
                builtin_dir.to_string_lossy().into_owned(),
                "--skill".to_string(),
                user_dir.to_string_lossy().into_owned(),
                "--skill".to_string(),
                standalone_browser_dir.to_string_lossy().into_owned(),
            ]
        );

        // Respect explicit `--no-skills` in user launch args.
        let no_skills_args = resolve_launch_args(&["--no-skills".to_owned()], "Pi").unwrap();
        assert!(collect_pi_skill_args(&skills, &no_skills_args).is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn detects_plan_mode_from_runtime_mode_or_model_options() {
        let base =
            |runtime_mode: RuntimeMode,
             options: Option<Vec<goat2_contracts::ProviderOptionSelection>>| {
                goat2_contracts::EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: goat2_contracts::ProviderInstanceId::from("pi"),
                    model_selection: goat2_contracts::ModelSelection {
                        instance_id: goat2_contracts::ProviderInstanceId::from("pi"),
                        model: "default".into(),
                        options,
                    },
                    runtime_mode,
                    cwd: "/tmp".into(),
                }
            };

        assert!(!is_plan_engine_config(&base(RuntimeMode::FullAccess, None)));
        assert!(!is_plan_engine_config(&base(
            RuntimeMode::ApprovalRequired,
            None
        )));
        assert!(is_plan_engine_config(&base(
            RuntimeMode::Unknown("plan".into()),
            None
        )));
        let mut explicit_default = base(RuntimeMode::Unknown("plan".into()), None);
        explicit_default.interaction_mode = Some(goat2_contracts::ProviderInteractionMode::Default);
        assert!(!is_plan_engine_config(&explicit_default));
        assert!(is_plan_engine_config(&base(
            RuntimeMode::Unknown("session/planMode".into()),
            None
        )));
        assert!(!is_plan_engine_config(&base(
            RuntimeMode::Unknown("default".into()),
            None
        )));

        for key in [
            "mode",
            "interactionMode",
            "permissionMode",
            "collaborationMode",
        ] {
            let cfg = base(
                RuntimeMode::FullAccess,
                Some(vec![goat2_contracts::ProviderOptionSelection {
                    id: key.into(),
                    value: ProviderOptionSelectionValue::Text("plan".into()),
                }]),
            );
            assert!(
                is_plan_engine_config(&cfg),
                "expected plan for option {key}"
            );
            let mut explicit_default = cfg.clone();
            explicit_default.interaction_mode =
                Some(goat2_contracts::ProviderInteractionMode::Default);
            assert!(
                !is_plan_engine_config(&explicit_default),
                "explicit Default must override option {key}"
            );

            let non_plan = base(
                RuntimeMode::FullAccess,
                Some(vec![goat2_contracts::ProviderOptionSelection {
                    id: key.into(),
                    value: ProviderOptionSelectionValue::Text("default".into()),
                }]),
            );
            assert!(
                !is_plan_engine_config(&non_plan),
                "expected non-plan for option {key}"
            );
        }

        let unrelated = base(
            RuntimeMode::FullAccess,
            Some(vec![goat2_contracts::ProviderOptionSelection {
                id: "thinking".into(),
                value: ProviderOptionSelectionValue::Text("plan".into()),
            }]),
        );
        assert!(!is_plan_engine_config(&unrelated));
    }
}
