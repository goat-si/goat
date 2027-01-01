//! Per-thread actor: the thread's mailbox and lane.
//!
//! One run at a time. Queue state lives in the store's fold (`queuedInputs`, `heldInputs`), so
//! a restart resumes it; the actor keeps only what dies with the process: the engine session,
//! the run slot, the Stop hold and timers.
//!
//! Follow-up semantics follow GOAT v1 (`docs/lanes/PART1.md`, PRD runtime.md):
//! - `steer` into a running turn; a steer the engine declines after admission stays queued and
//!   runs as the next turn with the same inputId (v1 `EffectWorker.ts:310-360`).
//! - `followup` waits for the next turn; `collect` merges inputs within the collect window.
//! - `interrupt` (explicit "stop and send") interrupts the turn and goes first.
//! - Stop interrupts the turn, holds the queue and stops wait-mode children; async children keep
//!   running (v1 `ChildNeedsStop.ts`, `orchestrationV2.ts:3231-3242`). The next user input or
//!   `resume_queue` releases the hold.

use std::sync::Arc;
use std::time::Instant;

use goat2_contracts::limits::CHILD_SUMMARY_MAX_BYTES;
use goat2_contracts::text::clamp_bytes;
use goat2_contracts::{
    AssistantMessagePhase, ChatAttachment, ChildReported, ChildResultStatus, ContentStreamKind,
    CreationSource, DeliveredAs, DeliveryOutcome, EngineTurnRef, FollowUpMode, InputAccepted,
    InputChanged, InputDelivered, InputId, InputKind, InputMode, InputSource, InputSteerRead,
    InputSteering, ItemCompleted, ItemId, LogEvent, MergeBackSource, QueuedInput, RequestId,
    RequestKind, RequestOpened, RequestOutcome, RequestResolved, RunAccepted, RunFinished, RunId,
    RunOutcome, RunStarted, ThreadCard, ThreadCursor, ThreadId, ThreadKind, TurnItem, TurnItemBody,
    TurnItemStatus,
};
use tokio::sync::{mpsc, oneshot};

use super::sched::{Priority, RunPermit};
use super::side_chat::{engine_inputs, live_answers};
use super::{ChildOutcome, Host};
use crate::api::{Reason, ReportOutcome};

/// Settles an admitted engine start when dropped (`Host::settle_start`; idempotent).
struct SettleStart(Host, u64);

impl Drop for SettleStart {
    fn drop(&mut self) {
        self.0.settle_start(self.1);
    }
}
use crate::engine::{
    EngineError, EngineEvent, EngineHandle, EngineSession, McpEndpoint, ProgramStatus,
    RequestAnswer, SessionSpec, SteerResult, TurnOutcome, TurnSettings, TurnStartResult,
};

use crate::terminal::TerminalInfo;
use crate::util::new_id;

/// Keeps source admission paused until the native fork has finished or its caller is cancelled.
pub(crate) struct ForkHeadGuard {
    tx: mpsc::UnboundedSender<Msg>,
    id: String,
}

impl Drop for ForkHeadGuard {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::ReleaseForkHead {
            id: self.id.clone(),
        });
    }
}

pub(crate) async fn acquire_fork_head(
    tx: mpsc::UnboundedSender<Msg>,
    expected_engine_ref: goat2_contracts::EngineRef,
    expected_seq: u64,
) -> Result<ForkHeadGuard, Refusal> {
    let guard = ForkHeadGuard {
        tx,
        id: new_id("fork_hold"),
    };
    let (reply, received) = oneshot::channel();
    guard
        .tx
        .send(Msg::AcquireForkHead {
            id: guard.id.clone(),
            expected_engine_ref,
            expected_seq,
            reply,
        })
        .map_err(|_| Refusal::new(Reason::NotAvailable, "source actor unavailable"))?;
    received
        .await
        .map_err(|_| Refusal::new(Reason::NotAvailable, "source actor unavailable"))??;
    Ok(guard)
}

/// Poll a turn-start future once synchronously so engines submit their start command before
/// yielding, then watch `stopped_during_start` / `start_stop_notify` and re-send
/// `session.interrupt("")` if Stop raced between `begin_start_dispatch` and first poll.
async fn await_start_with_stop_watch(
    session: &dyn EngineSession,
    stopped_during_start: &std::sync::atomic::AtomicBool,
    start_stop_notify: &tokio::sync::Notify,
    start_fut: impl std::future::Future<Output = TurnStartResult>,
) -> TurnStartResult {
    tokio::pin!(start_fut);
    let first_poll = std::future::poll_fn(|cx| {
        std::task::Poll::Ready(std::future::Future::poll(start_fut.as_mut(), cx))
    })
    .await;
    match first_poll {
        std::task::Poll::Ready(res) => res,
        std::task::Poll::Pending => {
            let mut reinterrupted = false;
            if stopped_during_start.load(std::sync::atomic::Ordering::SeqCst) {
                reinterrupted = true;
                let _ = session.interrupt("").await;
            }
            loop {
                if reinterrupted {
                    break start_fut.await;
                }
                let notified = start_stop_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if stopped_during_start.load(std::sync::atomic::Ordering::SeqCst) {
                    reinterrupted = true;
                    let _ = session.interrupt("").await;
                    continue;
                }
                tokio::select! {
                    res = &mut start_fut => break res,
                    () = &mut notified => {
                        if stopped_during_start.load(std::sync::atomic::Ordering::SeqCst) {
                            reinterrupted = true;
                            let _ = session.interrupt("").await;
                        }
                    }
                }
            }
        }
    }
}

pub use goat2_host_ports::core::switch_blocker;

fn classify_engine_inputs(
    driver: &goat2_contracts::EngineDriver,
    queued: &[QueuedInput],
    inputs: &mut [crate::engine::EngineInput],
) {
    for (source, input) in queued.iter().zip(inputs) {
        input.kind = queued_input_kind(driver, source);
    }
}

fn queued_input_kind(
    driver: &goat2_contracts::EngineDriver,
    input: &QueuedInput,
) -> goat2_engine_api::EngineInputKind {
    goat2_engine_api::classify_input(
        driver,
        &input.text,
        !input.attachments.is_empty() || !input.context_records.is_empty(),
    )
}

fn is_native_compaction(
    driver: &goat2_contracts::EngineDriver,
    batch: &[QueuedInput],
    continuation: bool,
) -> bool {
    !continuation
        && matches!(batch, [input] if matches!(queued_input_kind(driver, input), goat2_engine_api::EngineInputKind::Compact { .. }))
}

#[cfg(test)]
mod compact_input_classification_tests;

/// How long a turn waits for the engine's native skill list before it goes out as written.
const NATIVE_SKILL_DISCOVERY_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Test-only fault injection: the next preparation task of each listed thread panics.
#[cfg(test)]
static PANIC_PREPARATION: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<ThreadId>>,
> = std::sync::LazyLock::new(Default::default);

enum Phase {
    Idle,
    WaitingPermit,
    Starting(RunPermit),
    Running(Box<ActiveRun>),
}

/// The one run a Stop is about (`expectedRunId`).
#[derive(Clone)]
pub struct StopFence {
    pub(crate) run: RunId,
    /// Set once another run registered: the Stop is answered `stale_run` and does nothing more.
    pub(crate) overtaken: Arc<tokio::sync::SetOnce<()>>,
}

pub(crate) fn stale_stop() -> Refusal {
    Refusal::new(Reason::StaleRun, "another run is active now")
}

/// A missing fence permits the ordinary Stop; a fenced Stop requires the same active run.
fn stop_fence_matches(expected: Option<&RunId>, active: Option<&RunId>) -> bool {
    expected.is_none() || expected == active
}

#[cfg(test)]
mod stall_stop_fence_tests;

#[cfg(test)]
mod checkpoint_stop_tests;

struct ActiveRun {
    run_id: RunId,
    turn_id: String,
    /// When the engine took the turn (ms since the epoch).
    started_ms: i64,
    permit: RunPermit,
    /// The actual settings of the turn. Changes to the card apply to subsequent turns.
    settings: Box<TurnSettings>,
    /// Set when an engine request id must map back (key -> request).
    engine_requests: Vec<(String, RequestId)>,
    /// Inputs this run's turn accepted as steers and the engine has not settled yet: a later
    /// `SteerUpdated` Cancelled may requeue only these, each once.
    steered: Vec<InputId>,
    /// Steers this run accepted and which of them the engine read (an end-of-turn settle
    /// checks both; `steered` shrinks as the engine reads them).
    steers: Box<RunSteers>,
    /// `signin` requests opened for this run, closed when the run ends. Engine handles are
    /// tracked separately in `signin_keys`.
    signins: Vec<RequestId>,
    usage: Option<Box<goat2_contracts::ThreadTokenUsageSnapshot>>,
    /// A Stop (or an interrupt-mode input) was sent to this turn and the engine has not answered
    /// yet: nothing is steered into it, and a person's send starts the next run once it ends
    /// (v1 Orchestrator.ts:5563-5571, no steer into a run a Stop reached).
    stopping: bool,
    /// Native goal continuations do not use a person-controlled pause.
    persistent: bool,
    pause_requested: bool,
    /// Interrupted on its own ([Host::interrupt_thread]): its wait-mode children are not stopped
    /// when it ends, only released from their waits.
    no_cascade: bool,
    /// When `no_cascade` is false, whether automatic wait-child cascade holds each child's queue.
    cascade_hold: bool,
    /// Why and by whom it was interrupted ([Host::interrupt_thread], or a person's Stop, which
    /// records stoppedBy person), written on its run.finished only when it ends interrupted.
    /// The only source of run.finished stoppedBy. Boxed: rare, and Phase stays small.
    interrupted_by: Option<Box<InterruptedBy>>,
    /// Boxed turn-digest metadata (raw user messages + touched file paths) so `Phase` stays small.
    digest_capture: Box<RunDigestCapture>,
    /// The run's wait on its model: retries the engine announced, silence ([super::provider_wait]).
    wait: Box<super::provider_wait::ProviderWatch>,
    /// True once this run reported a provider usage limit (`EngineEvent::UsageLimited` or
    /// `ProviderRetry` with `ProviderFailureClass::UsageLimit`).
    usage_limited: bool,
    /// In-turn assistant stream reconciliation across provider retries.
    retry_recovery: Box<goat2_host_kit::stream_retry_recovery::StreamRetryRecovery>,
    /// The latest message that may be the answer, held back while files wait for it
    /// ([goat2_host_kit::reply_files]).
    held_reply: Option<Box<ItemCompleted>>,
    /// Aside runs this turn for an account that shares its thread. Dropped with the run, which ends what its calls got.
    aside_turn: Option<goat2_host_ports::mcp::aside_turns::AsideTurnLease>,
}

/// Captured structured digest fields for an active run (zero raw tool dumps).
#[derive(Default)]
struct RunDigestCapture {
    user_messages: Vec<String>,
    touched_paths: Vec<String>,
    source_kind: crate::memory::boilerplate::TurnOriginKind,
    system_inputs: Vec<InputId>,
    /// Whether a person's own message started the run (its first input), set once.
    started_by_person: Option<bool>,
    /// A person's own `/goal` came in with the run ([thread_rules::starts_goal]): a goal run.
    person_goal: bool,
}

impl RunDigestCapture {
    fn digest_origin(&self, webhook: bool) -> crate::memory::boilerplate::TurnOriginKind {
        use crate::memory::boilerplate::TurnOriginKind;
        if !self.user_messages.is_empty() {
            TurnOriginKind::HumanDirect
        } else if webhook {
            TurnOriginKind::Webhook
        } else {
            self.source_kind
        }
    }

    fn allow_assistant_answer(&self, webhook: bool) -> bool {
        !self.user_messages.is_empty()
            && self.source_kind == crate::memory::boilerplate::TurnOriginKind::HumanDirect
            && !webhook
    }

    fn capture_input(&mut self, q: &QueuedInput) {
        use crate::memory::boilerplate::TurnOriginKind;
        let person = || crate::core::queue_policy::is_person_queued(q);
        self.started_by_person.get_or_insert_with(person);
        self.person_goal |= goat2_host_ports::thread_rules::starts_goal(q);
        let origin = if matches!(q.source, InputSource::Child { .. }) {
            TurnOriginKind::SubagentWorker
        } else if q.created_by == Some(goat2_contracts::Actor::Agent)
            || q.sender_thread_id.is_some()
        {
            if q.sender_thread_id.is_some() {
                TurnOriginKind::PeerBot
            } else {
                TurnOriginKind::BotApi
            }
        } else if q.creation_source == Some(CreationSource::Mcp) {
            TurnOriginKind::BotApi
        } else if !q.source.is_human()
            || q.created_by
                .as_ref()
                .is_some_and(|actor| *actor != goat2_contracts::Actor::User)
            || q.creation_source.as_ref().is_some_and(|source| {
                !matches!(source, CreationSource::Web | CreationSource::Mobile)
            })
        {
            TurnOriginKind::Routine
        } else {
            TurnOriginKind::HumanDirect
        };
        if matches!(q.source, InputSource::System) {
            self.system_inputs.push(q.input_id.clone());
        }
        if origin != TurnOriginKind::HumanDirect {
            if self.source_kind == TurnOriginKind::HumanDirect {
                self.source_kind = origin;
            }
        } else {
            let summary =
                goat2_host_kit::media_turn::effective_turn_summary(&q.text, &q.attachments);
            if !summary.is_empty() {
                self.user_messages.push(summary);
            }
        }
    }
}

/// [ActiveRun::interrupted_by].
struct InterruptedBy {
    reason: Option<String>,
    stopped_by: Option<goat2_contracts::StoppedBy>,
}

struct StartedPayload {
    pgen: u64,
    start: u64,
    cwd: String,
    result: Result<EngineHandle, String>,
    usage_epoch: u64,
    capabilities: StartedSessionCapabilities,
    approval_guards: Vec<crate::secrets::approval_values::ApprovalValueRegistration>,
    frozen_l1: Option<crate::memory::context::FrozenL1Context>,
    resumed_memory_state: Option<crate::memory::context::PersistedSessionMemoryState>,
    memory_policy: Option<MemoryPolicy>,
    memory_free_instructions: Option<crate::engine::Instructions>,
}

#[derive(Debug, Clone, Default)]
pub struct StartedSessionCapabilities {
    has_goat_tools: bool,
    screen_capable: bool,
    provider_instance_id: String,
    initial_caps: crate::skills::builtin::SessionCapabilityMask,
    /// The tools its bot had at the start: the driver keeps the session to the skills in them.
    bot_tools: Option<goat2_contracts::BotTools>,
    /// The access mode it starts in ([Session::modes]).
    modes: Option<(goat2_contracts::RuntimeMode, bool)>,
    /// The servers this session was given, for MCP telemetry; published once it registers.
    mcp_config: Option<crate::diagnostics::McpSessionConfig>,
    policy: Option<(u64, goat2_contracts::bot::BotSessionCapabilities)>,
    /// Owning bot id + durable `bot_reset_fence::current_epoch` captured under the memory read
    /// fence before building session instructions, checked again on admission in `started.rs`.
    bot_reset_epoch: Option<(String, u64)>,
    /// Host-local MCP server mutation epoch captured before reading this session's settings.
    mcp_servers_epoch: Option<u64>,
    /// Redacted MCP server configuration fingerprint read with that epoch.
    mcp_servers_fingerprint: Option<u64>,
    /// Goes to [crate::core::Runtime::vault_fence] with the session.
    vault_fence: Option<Box<crate::core::session_fence::StartedFence>>,
    /// The sign-in's transfer fingerprint before the engine started.
    transfer_fingerprint: Option<String>,
}

/// In-memory fingerprint of the redacted external MCP server settings snapshot. Secret bytes are
/// never part of `settings.mcp_servers`; writes that only replace secret bytes still change the
/// companion mutation epoch, so this hash never needs plaintext.
fn mcp_server_settings_fingerprint(settings: &goat2_contracts::HostSettings) -> u64 {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_vec(&settings.mcp_servers)
        .unwrap_or_default()
        .hash(&mut hasher);
    hasher.finish()
}

fn mcp_server_snapshot_is_current(
    host: &Host,
    epoch: Option<u64>,
    fingerprint: Option<u64>,
) -> bool {
    let current_epoch = host
        .inner
        .mcp
        .mcp_servers()
        .as_ref()
        .ok()
        .map(|store| store.mutation_epoch());
    let current_fingerprint = Some(mcp_server_settings_fingerprint(&host.inner.settings.get()));
    epoch == current_epoch && fingerprint == current_fingerprint
}

/// Reduces a session's MCP servers to a telemetry config (names and keyed digests only).
fn mcp_telemetry_config(
    telemetry: &crate::diagnostics::McpTelemetry,
    driver_kind: &str,
    has_goat_tools: bool,
    servers: &[crate::engine::ResolvedExternalMcpServer],
) -> crate::diagnostics::McpSessionConfig {
    use crate::diagnostics::{McpLaunch, McpServerLaunch};
    let launches: Vec<McpServerLaunch> = servers
        .iter()
        .map(|s| McpServerLaunch {
            name: s.name.clone(),
            provider_name: s.provider_name.clone(),
            launch: match &s.transport {
                crate::engine::ExternalMcpTransport::Stdio { command, args, .. } => {
                    McpLaunch::Stdio {
                        command: command.clone(),
                        args: args.clone(),
                    }
                }
                crate::engine::ExternalMcpTransport::Http { .. } => McpLaunch::Http,
            },
        })
        .collect();
    telemetry.session_config(driver_kind, has_goat_tools, &launches)
}

struct Session {
    pgen: u64,
    session: Arc<dyn EngineSession>,
    /// The effective workspace cwd this engine session was launched in.
    cwd: String,
    /// The access mode the engine runs in, and whether that is Plan mode ([Actor::modes_outdated]).
    modes: Option<(goat2_contracts::RuntimeMode, bool)>,
    /// The engine reference this session runs (used for session-memory sidecar persistence).
    engine_ref: goat2_contracts::EngineRef,
    /// The engine driver this session runs (from its EngineRef at start): recorded on each
    /// run.accepted.
    driver: goat2_contracts::EngineDriver,
    /// The instance's usage epoch when this session's settings were read.
    usage_epoch: u64,
    /// Whether this session was launched with a live GOAT MCP endpoint.
    has_goat_tools: bool,
    /// Whether this session's driver/factory is permitted to execute `goat_screen_run`.
    screen_capable: bool,
    /// Provider instance id this session was launched with.
    provider_instance_id: String,
    /// The sign-in's AI-transfer fingerprint at the start, to notice another account since.
    transfer_fingerprint: Option<String>,
    /// Host-local MCP server mutation epoch this session's external server snapshot was built under.
    mcp_servers_epoch: Option<u64>,
    /// Redacted MCP server configuration fingerprint this session's snapshot was built from.
    mcp_servers_fingerprint: Option<u64>,
    /// Capability mask already announced to this live engine session (at start or via turn delta).
    injected_caps: crate::skills::builtin::SessionCapabilityMask,
    /// See [StartedSessionCapabilities::bot_tools].
    bot_tools: Option<goat2_contracts::BotTools>,
    /// Approval-redaction guards for resolved external MCP server secrets injected into this
    /// engine process; dropped automatically in [Actor::drop_session].
    _secret_guards: Vec<crate::secrets::approval_values::ApprovalValueRegistration>,
    capability_policy: Option<(u64, goat2_contracts::bot::BotSessionCapabilities)>,
    /// Frozen session-start L1 snapshot (`l1_hash` immutable for the lifetime of this session).
    frozen_l1: Option<crate::memory::context::FrozenL1Context>,
    /// P0-01.8 (v1 #3973): the memory policy (generation, ceiling) `frozen_l1` was built under.
    /// Some engines send the session's instructions again with every turn (Codex: turn/start
    /// additionalContext), so once that policy no longer holds (memory turned off, the ceiling
    /// changed) the session is not used again: the next turn goes on a fresh session without
    /// that memory ([Actor::session_memory_withdrawn]).
    memory_policy: Option<MemoryPolicy>,
    /// P0-01.8: the instructions this session started with, built without `<goat_memory>` (Some
    /// only with `frozen_l1`): what [EngineSession::withdraw_memory] replaces the engine's copy
    /// with once that memory is withdrawn.
    memory_free_instructions: Option<crate::engine::Instructions>,
    /// P0-01.8: the [EngineSession::withdraw_memory] call of this session (at most one per
    /// session), once asked.
    memory_withdrawal: Option<SessionWithdrawal>,
    /// True once a bot-memory reset explicitly revoked injected memory for this live session.
    memory_forced_withdrawn: bool,
    /// True once this session's `Provided` L1 memory receipt has been recorded.
    provided_receipt_recorded: bool,
    /// Per-session deduplication set of already-injected `<recalled_memories>` chunk keys.
    recalled_chunks: std::collections::HashSet<(String, String)>,
    /// Number of turns in this session that already received `<recalled_memories>`.
    recalled_turns_count: u32,
    /// Most recent raw user message in this session (context for short follow-up recall queries).
    last_user_message: Option<String>,
}

/// Outcome of resolving a thread's owning bot lineage.
#[derive(Debug, Clone)]
pub enum OwningBotResolution {
    /// Thread belongs to a live bot profile (directly or via local ancestor lineage).
    Found(Box<goat2_contracts::BotProfile>),
    /// Thread itself is `ThreadKind::Bot` or names/descends from a bot whose profile no longer
    /// exists (deleted/orphaned bot): callers must fail closed on shared memory.
    OrphanedBot,
    /// Ordinary user thread or worker spawned under user threads (no bot lineage).
    NotABot,
}

/// Resolves the owning [`goat2_contracts::BotProfile`] for a thread (or detects an orphaned bot
/// lineage):
/// - For `ThreadKind::Bot` (or any card with `bot_id`), looks up the bot directly.
/// - For any descendant thread (workers via `card.parent`, launched threads via local
///   `card.launched_by`, or side chats via `card.side_chat_of`), walks the whole lineage (each
///   thread once, which also ends a cycle) so sub-threads or threads launched by a bot (or by its
///   workers) inherit its `exclude_shared_memory` boundary and can never bypass isolation.
pub fn resolve_owning_bot_status(host: &Host, card: &ThreadCard) -> OwningBotResolution {
    let lookup_by_bot_id = |bot_id: &goat2_contracts::BotId| {
        host.inner
            .bot
            .lock_bots()
            .expect("bots")
            .iter()
            .find(|b| &b.bot_id == bot_id)
            .cloned()
    };

    let mut saw_bot_lineage = card.kind == ThreadKind::Bot || card.bot_id.is_some();

    if card.kind == ThreadKind::Bot
        && let Some(bot) = crate::bot::registry::bot_of_thread(host, &card.id)
    {
        return OwningBotResolution::Found(Box::new(bot));
    }
    if let Some(bot_id) = card.bot_id.as_ref()
        && let Some(bot) = lookup_by_bot_id(bot_id)
    {
        return OwningBotResolution::Found(Box::new(bot));
    }

    let mut visited = std::collections::HashSet::new();
    visited.insert(card.id.clone());

    let mut queue = std::collections::VecDeque::new();
    // B-14: no hop limit, the visited set bounds the walk to the threads on this machine.
    let enqueue_ancestors =
        |c: &ThreadCard,
         visited: &mut std::collections::HashSet<ThreadId>,
         queue: &mut std::collections::VecDeque<ThreadId>| {
            let launched = (c.launched_by.as_ref())
                .filter(|l| l.environment_id.is_none())
                .map(|l| ThreadId::new(l.thread_id.as_str()));
            let ancestors = [c.parent.as_ref().map(|p| p.thread_id.clone()), launched];
            for tid in ancestors
                .into_iter()
                .chain([c.side_chat_of.clone()])
                .flatten()
            {
                if visited.insert(tid.clone()) {
                    queue.push_back(tid);
                }
            }
        };

    enqueue_ancestors(card, &mut visited, &mut queue);

    while let Some(ancestor_id) = queue.pop_front() {
        if let Some(bot) = crate::bot::registry::bot_of_thread(host, &ancestor_id) {
            return OwningBotResolution::Found(Box::new(bot));
        }
        let Some(ancestor_card) = host.inner.store.card(&ancestor_id) else {
            continue;
        };
        if ancestor_card.kind == ThreadKind::Bot || ancestor_card.bot_id.is_some() {
            saw_bot_lineage = true;
        }
        if let Some(bot_id) = ancestor_card.bot_id.as_ref()
            && let Some(bot) = lookup_by_bot_id(bot_id)
        {
            return OwningBotResolution::Found(Box::new(bot));
        }
        enqueue_ancestors(&ancestor_card, &mut visited, &mut queue);
    }
    if saw_bot_lineage {
        OwningBotResolution::OrphanedBot
    } else {
        OwningBotResolution::NotABot
    }
}

/// Resolves the owning [`goat2_contracts::BotProfile`] for a thread, returning `None` for both
/// non-bot threads and orphaned bot lineages.
pub fn resolve_owning_bot(host: &Host, card: &ThreadCard) -> Option<goat2_contracts::BotProfile> {
    match resolve_owning_bot_status(host, card) {
        OwningBotResolution::Found(bot) => Some(*bot),
        OwningBotResolution::OrphanedBot | OwningBotResolution::NotABot => None,
    }
}

/// An armed end-of-turn settle (v1 ThreadSettlementAfterRun.ts `make` / `settleAfterRun`).
struct SettleAfter {
    /// The run the agent asked from; it settles once, after that run.
    run_id: RunId,
    /// Steers that run had accepted when the settle was asked: a later one leaves the thread
    /// active (v1 :124-133, a steer completed after `requestedAt`).
    steers: usize,
    /// Steers accepted before the request and not read yet: the engine reading one after the
    /// request also leaves the thread active (v1 judges by when the engine completed it).
    unread: Vec<InputId>,
    /// The asked run ended completed; from here only automatic follow-ups may run before the
    /// settle (v1 :37-73).
    run_done: bool,
    /// v1 gives up after `SETTLE_AFTER_RUN_WAIT_MS` (24 h, ThreadManagementService.ts:464).
    deadline: Instant,
}

/// A run's steers: how many it accepted (never decreases; a cancelled steer goes back to the
/// queue) and which ones the engine reported read (`SteerUpdated` Completed).
#[derive(Debug, Clone, Default)]
struct RunSteers {
    accepted: usize,
    read: Vec<InputId>,
}

struct PendingGoalControl {
    action: goat2_contracts::GoalControlAction,
    reply: Reply<goat2_contracts::GoalControlResult>,
}

const SETTLE_AFTER_RUN_WAIT: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

struct Actor {
    bot_conversation: bool,
    host: Host,
    id: ThreadId,
    parent: Option<ThreadId>,
    /// A workspace preparation task is running (P5-W).
    preparing: bool,
    /// The current preparation attempt; results of earlier attempts are ignored.
    preparation_gen: u64,
    /// Stops the running preparation (Stop, task cancel): cooperative, see `prepare_cancellable`.
    preparation_cancel: Option<tokio::sync::watch::Sender<bool>>,
    phase: Phase,
    session: Option<Session>,
    /// The task waiting for this thread's run slot; aborting it withdraws the request.
    permit_wait: Option<tokio::task::AbortHandle>,
    plan_probe_wait: Option<tokio::task::AbortHandle>,
    permit_generation: u64,
    pgen: u64,
    held: bool,
    stranded: goat2_host_kit::stranded_queue::StrandedQueue,
    auth_held: bool,
    fork_holds: std::collections::HashSet<String>,
    /// Wait-mode children with live waiters stopped when this parent's run stopped: maps child
    /// thread id to the active run id observed at stop time (None if still starting), so only that
    /// exact interrupted attempt skips enqueuing a spurious wake input.
    stopped_wait_children: std::collections::HashMap<ThreadId, Option<RunId>>,
    /// The run's shared hold on its working folder (worktree/lease.rs): from just before the
    /// engine starts the run until the run ends, so cleanup never moves the folder under it.
    workspace_hold: Option<crate::worktree::lease::SharedHold>,
    portable_delivered: bool,
    /// A queued start picked this input to run alone; the Stop hold stays for the rest. The run
    /// that starts with it consumes it; a Stop clears it.
    start_only: Option<InputId>,
    /// Inputs a person asked for without writing them ([crate::core::queue_policy::BatchRules::asked]).
    asked: Vec<InputId>,
    /// The queue hold is [Actor::park_archived]'s, no person's Stop.
    parked: bool,
    /// That queued start's answer, until its run.started is written or the start waits.
    start_reply: Option<Reply<Option<RunId>>>,
    /// A pending non-chat 1-click goal control waiting on a permit or cold session startup.
    pending_goal_control: Option<PendingGoalControl>,
    /// Inputs admitted to start (`input.accepted startsRun`) may still be waiting for their run;
    /// [Actor::withdraw_starts] reads the fold only while this is set.
    starts_admitted: bool,
    /// The run slot looked free when this start asked for it (a waiting permit otherwise means
    /// the run waits for admission: its inputs are queued, not starting).
    start_admitted: bool,
    /// A cancelled start can still return a live process. Keep the hand-off fenced until reaped.
    pending_starts: usize,
    /// Dropped when the start is withdrawn, which ends its wait for the sandbox test.
    start_wait: Option<tokio::sync::oneshot::Sender<()>>,
    /// Read the durable TUI marker on the first admission and after every hand-off attempt.
    tui_check_needed: bool,
    /// Queued work waits for the terminal UI: one waiter is armed (see [Msg::TuiReleased]).
    tui_wait_armed: bool,
    /// A pre-run checkpoint a Stop stopped waiting for: it runs to its end on its own task (its
    /// revert invalidation and undo refs are never cut short), and the next start waits for it.
    abandoned_checkpoint: Option<crate::checkpoint::StartTask>,
    not_before: Option<Instant>,
    disk_retry_until: Option<Instant>,
    disk_retry_wait: Option<tokio::task::AbortHandle>,
    /// The start found the worktree folder missing and its restore is running: nothing starts
    /// until it ends ([Msg::WorkspaceRecreated]).
    workspace_restoring: bool,
    /// Why the last restore of the missing worktree failed: the next start fails without
    /// starting the engine (the person gets Retry or drop with this reason), and a Resend tries
    /// the restore again.
    restore_failure: Option<String>,
    idle_gen: u64,
    idle_read_only: bool,
    /// When the engine last went idle, or stopped for idleness ([Actor::reclaim_idle_engine]).
    idle_since: Instant,
    /// When the armed provider-wait timer fires (one at a time; see [Self::arm_wait_check]).
    wait_timer_at: Option<Instant>,
    /// Snooze `(snoozed_until, snoozed_at)` placed by `snooze_limited_threads`, cleared on any
    /// manual snooze/unsnooze/settle/pin/archive so user snoozes are never mistaken for actor-owned.
    usage_limit_snooze: Option<(String, String)>,
    /// Reset timestamp we already attempted to auto-snooze for in the current episode, so manual
    /// unsnooze is not overwritten by a subsequent retry notification for the same reset.
    usage_limit_snooze_attempted_until: Option<String>,
    /// Runs in a row that hit a usage limit with an unknown reset since the last completed run:
    /// the backoff step of the next fallback expiry ([usage_limit::usage_limit_recheck_ms]).
    usage_limit_recheck_streak: u32,
    /// When an engine's AuthRequired last re-probed this thread's provider instance.
    auth_reprobed_at: Option<Instant>,
    /// `signin` requests the engine raised outside any turn, closed when the session ends.
    session_signins: Vec<RequestId>,
    /// In-turn `signin` requests preserved across a failed turn (`TurnFinished(Failed)`) so the
    /// person can still see and answer them; closed on a later completed/interrupted run, a
    /// replacement `AuthRequired`, or when the engine session stops.
    preserved_signins: Vec<RequestId>,
    signin_keys: Vec<(RequestId, String)>,
    /// Engine sign-in keys whose decline failed: retried at the next run end and before the
    /// engine stops, so no engine request is left waiting without a retry.
    undeclined_signin_keys: Vec<String>,
    /// Engine sign-in keys already answered or declined in this session. Each key is answered
    /// at most once: later events naming one are ignored.
    settled_signin_keys: std::collections::HashSet<String>,
    /// Runless engine requests of this session (`SessionRequestOpened`): engine key -> request.
    /// Open until the person answers, the engine closes it, or the session ends.
    session_requests: Vec<(String, RequestId)>,
    /// Those of [Actor::session_requests] the engine raised with neither a card nor an item id: it
    /// named no options, so Accept and Decline fit. A card the host left out is never here.
    cardless_session_requests: std::collections::HashSet<RequestId>,
    /// An end-of-turn settle the thread's own agent asked for (`thread.organize` settle during
    /// its turn; v1 ThreadSettlementAfterRun.ts). Kept in memory only, as v1 kept its fiber.
    settle_after: Option<SettleAfter>,
    /// The last run that ended here, its outcome and the steers it took: an end-of-turn settle
    /// asked just as that run ended still applies to it (v1 waits on the run, ended or not).
    last_run_end: Option<(RunId, RunOutcome, RunSteers)>,
    /// A run end kept back while the thread goes on with another account ([account_move]).
    untold_end: Option<account_move::UntoldEnd>,
    /// Set while a switch leaves the thread's usage-limit request to the retry that follows it.
    keep_usage_limit: bool,
    /// When a fenced thread tries its log again, how that wait grows, and when it last came back.
    fence_retry_at: Option<Instant>,
    fence_backoff: goat2_host_kit::backoff::BackoffPolicy,
    fence_lifted_at: Option<Instant>,
    /// Set by [Msg::Delete]: every later message is refused (the thread is gone).
    deleted: bool,
    /// Set by [Msg::Forget]: the host no longer routes to this actor.
    forgotten: bool,
    /// Session request keys already answered or closed in this session (each at most once).
    settled_session_keys: std::collections::HashSet<String>,
    /// Continuation inputs of this session (`ContinuationRequested`): input -> engine key.
    continuations: Vec<(InputId, String)>,
    /// Queued input IDs accepted from non-terminal PR watch progress wakes (`pr-watch:progress:`),
    /// so `start_run` marks `Runtime.latest_run_background_wake` accurately.
    progress_wake_inputs: std::collections::HashSet<InputId>,
    /// A person's late answers to computer use cards whose run had ended (resolve.rs): the answer
    /// input, the card and the outcome. The run that input starts records the same decision for
    /// itself (begin_run.rs). In memory only: after a host restart the answer still reaches the
    /// agent and is in the log, and the agent asks again in its new run.
    carried_cua_answers: Vec<(InputId, RequestOpened, RequestOutcome)>,
    /// Set when this actor held a pull request watch update because a turn ran: once the thread
    /// is idle it asks the watch to send its updates (`pr_watch::flush_soon`).
    watch_updates_held: bool,
    /// Set while a pull request watch update is admitted as a steer: an engine refusal of it
    /// requeues it for the next turn (as a decline does) instead of dropping the update.
    steering_watch_wake: bool,
    /// Queued urgent board wakes (deferred by a hold or the engine): steered in at the running
    /// turn's next item or usage report. Not kept across a restart, where the queue runs anyway.
    urgent_wakes: Vec<InputId>,
    /// How many starts in a row ended because their Vault fence no longer fit.
    fence_restarts: u8,
    /// Set when a write to this thread's log fails. A failed write can leave the store refusing
    /// writes until restart, and an engine request nobody can see must not wait: the fenced
    /// thread stops its engine session and starts no run until the host restarts.
    /// Set when `reset_bot_memory` ran for this thread's owning bot; fences any in-flight
    /// `Phase::Starting` session and forces a fresh non-resumed session on the next start.
    memory_reset_pending: bool,
    fenced: std::sync::atomic::AtomicBool,
    /// Turns accepted in the current engine session and their runs (newest last, at most
    /// [TURN_RUNS_KEPT] settled ones): items a driver delivers after their turn ended
    /// (background subagents) go to their origin run. A turn with a live subagent is never
    /// evicted, so its subagent's late item always finds its run.
    turn_runs: std::collections::VecDeque<(String, RunId)>,
    /// Items ended runs streamed but never completed, stored as interrupted by
    /// [Actor::finish_run], with their turn: the engine's own item.completed for one of them
    /// arriving late (also after a later run) is not stored a second time. Kept as long as their
    /// turn is in [Actor::turn_runs] (a late item of a forgotten turn is dropped anyway).
    cut_items: std::collections::HashMap<ItemId, String>,
    /// The native subagents and workflows of this session (actor/live_work.rs). The engine is not
    /// idle-stopped while any runs (v1 keeps background subagents alive).
    native: goat2_engine_api::native_work::NativeWork,
    /// The last turn that finished as a run end, with its run: a native next-prompt suggestion
    /// names the turn after the run ended.
    last_finished_turn: Option<(String, RunId)>,
    tx: mpsc::UnboundedSender<Msg>,
    /// A new engine session of a bot thread: its first turn carries the brief.
    brief_due: Option<goat2_contracts::EngineRef>,
    /// A bot provider switch requested while the bot thread was busy: running work keeps its
    /// current model, and the switch is applied as soon as the thread becomes idle.
    deferred_bot_switch: Option<goat2_contracts::ModelSelection>,
    /// The deferred switch's last logged refusal, so a retry that refuses the same way logs
    /// nothing (as [crate::bot::models] reports a catalog pass's refusal once).
    deferred_switch_refusal: Option<(
        goat2_contracts::ModelSelection,
        crate::bot::models::ModelRefusal,
    )>,
}

impl Drop for Actor {
    fn drop(&mut self) {
        if let Some(wait) = self.permit_wait.take() {
            wait.abort();
        }
        if let Some(wait) = self.disk_retry_wait.take() {
            wait.abort();
        }
        if self.session.take().is_some() {
            self.host.inner.secrets.memory().on_session_ended();
        }
    }
}

/// Return type of [`Actor::turn_model`], factored out for readability and clippy's type-complexity
/// limit.
type TurnModelResult = Result<
    Option<(
        goat2_contracts::ModelSelection,
        Option<goat2_contracts::FallbackReason>,
    )>,
    (String, Option<Box<goat2_contracts::ModelUnavailable>>),
>;

/// Heap-allocated future returned by `#[inline(never)]` actor entry points so debug builds
/// (`opt-level = 0`) never accumulate the sum of every `Msg` arm's or callee's future temporaries
/// in a single thread stack frame.
type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

// The actor's free functions and types, by topic, re-exported at their old paths.
mod account_move;
mod bot_write;
mod msg;
mod redaction;
mod refusals;
mod spawn;
mod support;
mod turn_prep;
mod writes;
pub use msg::*;
pub(super) use redaction::*;
pub use refusals::unknown_send_mode;
pub(crate) use refusals::*;
pub(crate) use spawn::*;
pub use support::*;
pub use turn_prep::*;

// The rest of the actor's methods, by topic: one more impl Actor block in each module.
mod accept;
mod account_events;
mod begin_run;
pub(crate) mod board_wake;
mod clear_session;
mod engine_events;
mod fence;
mod finish;
mod google_purge;
mod handle;
mod handle_permits;
mod live_work;
mod permit;
mod persistence;
mod preparation;
mod private_output;
mod resolve;
mod session;
mod started;
mod steer;
mod stop;
mod switch;
pub mod usage_limit;
pub use usage_limit::AutoResumeOutcome;
mod waits;

#[cfg(test)]
mod agent_send_mode_tests;

#[cfg(test)]
mod native_skill_author_tests;

#[cfg(test)]
mod owner_context_mentions_tests;

#[cfg(test)]
mod screen_driver_tests;

#[cfg(test)]
mod first_report_tests;

#[cfg(test)]
mod authored_input_tests;

#[cfg(test)]
mod chat_approval_host_tests;

#[cfg(test)]
mod preparation_fence_tests;

#[cfg(test)]
mod native_subagent_limit_tests;

#[cfg(test)]
mod fork_guard_tests;

#[cfg(test)]
pub(crate) mod google_transfer_tests;

#[cfg(test)]
mod external_mcp_session_tests;

#[cfg(test)]
mod stream_retry_recovery_tests;

#[cfg(test)]
#[path = "actor/reply_files_order_tests.rs"]
mod reply_files_order_tests;

#[cfg(test)]
mod bot_write_idle_tests;

#[cfg(test)]
mod approval_options_tests;

#[cfg(test)]
mod fence_tests;

#[cfg(test)]
mod channel_priority_tests {
    use super::*;

    #[test]
    fn external_channel_sources_map_to_human_priority() {
        let discord = InputSource::Discord {
            connection_id: "d1".into(),
            guild_id: Some("g1".into()),
            guild_name: None,
            channel_id: "c1".into(),
            channel_name: None,
            thread_id: None,
            user_id: "u1".into(),
            user_name: None,
            is_direct_message: Some(false),
            message_id: "m1".into(),
        };
        let telegram = InputSource::Telegram {
            connection_id: "t1".into(),
            chat_id: "c1".into(),
            chat_title: None,
            message_thread_id: None,
            user_id: "u1".into(),
            user_name: None,
            is_direct_message: None,
            message_id: "m1".into(),
        };
        let sidecar = InputSource::Sidecar {
            slot_id: "relay-1".into(),
            slot_name: None,
            platform_name: None,
            sender_id: "sender-1".into(),
            sender_name: None,
            conversation_id: None,
            room_name: None,
            is_direct_message: None,
            event_key: "event-1".into(),
        };
        assert!(discord.is_human());
        assert!(telegram.is_human());
        assert!(sidecar.is_human());
        assert_eq!(priority_of(&discord), Priority::Human);
        assert_eq!(priority_of(&telegram), Priority::Human);
        assert_eq!(priority_of(&sidecar), Priority::Human);
        assert_eq!(priority_of(&InputSource::System), Priority::Background);
    }
}
