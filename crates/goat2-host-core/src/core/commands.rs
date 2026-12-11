//! UI commands (`ClientFrame` command variants) and the [WsHost] implementation.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::limits::BLOB_THRESHOLD_BYTES;
use goat2_contracts::{
    BotId, BotProfile, ChatAttachment, ChildStarted, EngineConfig, FollowUpMode, InputSource,
    ItemId, LogEvent, ModelSelection, ParentRef, ProviderInstanceId, RequestId, RunId, RuntimeMode,
    ThreadCard, ThreadChanged, ThreadCreated, ThreadId, ThreadKind, ThreadStatus, TurnItemBody,
};
use serde_json::Value;
use tokio::sync::{broadcast, oneshot};

use super::Host;
use super::actor::{InputAck, Msg, NewInput, QueueEdit, Refusal, Resolution};
use crate::api::{
    CardUpdate, Command, CommandError, CommandReply, CommandValue, Reason, StreamingItem,
    ThreadLive, WsHost, command_error,
};
use crate::providers::ProviderInstance;
use crate::store::{StoreError, ThreadStore};
use crate::thread_actions::OrganizeOp;
use crate::util::new_id;

// `require_local_thread_for_command` lives in goat2-host-ports (PART_HOT Wave 2 W2-ports): the WebSocket
// router refuses remote-owned threads with it.
pub(crate) use goat2_host_ports::core::commands::require_local_thread_for_command;

// The rest of the command handlers, by topic (PART_HOT W3 slice 2). Each module reads this one's
// names through `use super::*;` and its items are re-exported here, so `commands::<item>` paths hold.
pub mod artifact_ui;
mod computer_use;
mod create;
mod dedupe;
mod device_settings;
pub(crate) use device_settings::live_access_error;
mod execute_0_1;
mod execute_10_16;
mod execute_11_13;
mod execute_2_3;
mod execute_4_5;
mod execute_6_7;
#[cfg(any(test, feature = "test-support"))]
pub use execute_6_7::STALL_STOP_HOOK;
mod execute_8_9_14;
mod merge_back;
mod providers;
mod refresh;
pub(super) mod reset_bot_memory;
mod routing;
mod secrets;
mod send;
mod thread_change;
mod turn_item;
mod workspace;
pub mod worktree_handoff;
use self::computer_use::*;
pub use self::create::*;
pub(crate) use self::dedupe::*;
use self::execute_0_1::*;
pub(crate) use self::execute_2_3::*;
use self::execute_4_5::*;
#[cfg(not(test))]
use self::execute_6_7::*;
#[cfg(test)]
pub(crate) use self::execute_6_7::*;
use self::execute_8_9_14::*;
use self::execute_10_16::*;
use self::execute_11_13::*;
use self::merge_back::*;
pub(crate) use self::providers::*;
#[cfg(not(any(test, feature = "test-support")))]
use self::refresh::*;
#[cfg(any(test, feature = "test-support"))]
pub use self::refresh::*;
pub use self::routing::*;
use self::secrets::*;
pub(crate) use self::send::*;
pub use self::thread_change::*;
use self::turn_item::*;
use self::workspace::*;

/// Arguments recovered from an `input.accepted` log line at startup so a retry matches the
/// original send (or initial `start_thread`) while mismatched arguments or another command fail
/// with `idempotency_conflict`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebuiltInput {
    pub thread_id: ThreadId,
    pub text: String,
    pub attachments: Vec<ChatAttachment>,
    pub context_records: Vec<goat2_contracts::ComposerContextRecord>,
    pub first_input: bool,
    /// The thread's project (thread.created): a resent start_thread that names another project
    /// is not this start.
    pub project_id: Option<goat2_contracts::ProjectId>,
    /// `input.accepted.modelOverride`: a resend with another override (or none) is not this send.
    pub model_override: Option<Box<goat2_contracts::ReplyModelOverride>>,
}
#[cfg(test)]
mod dedupe_tests;

/// A remembered command result. `args: None` = rebuilt from the log at startup (checked via
/// `rebuilt` when recovered from `input.accepted`).
#[derive(Debug, Clone)]
pub struct DedupeEntry {
    pub args: Option<Value>,
    pub rebuilt: Option<RebuiltInput>,
    pub reply: CommandReply,
    /// A state-free command (`handoff_take_over`) or a refusal of a passing condition
    /// ([passing_refusal]): the key is reserved with its arguments, so another command reusing it
    /// is a conflict, but an identical repeat runs again instead of replaying `reply`.
    pub rerun: bool,
}

impl DedupeEntry {
    pub fn matches(&self, frame: &Command, args: &Value) -> bool {
        if let Some(saved) = &self.args {
            return saved == args;
        }
        if let Some(rebuilt) = &self.rebuilt {
            return match frame {
                Command::SendInput {
                    thread_id,
                    text,
                    attachments,
                    context_records,
                    model_override,
                    ..
                } => {
                    *thread_id == rebuilt.thread_id
                        && *text == rebuilt.text
                        && *model_override == rebuilt.model_override
                        && same_sent_attachments(
                            attachments.as_deref().unwrap_or(&[]),
                            &rebuilt.attachments,
                        )
                        && context_records.as_deref().unwrap_or(&[])
                            == rebuilt.context_records.as_slice()
                }
                // C5-36: a resent start with other attachments is not this start (review P1)
                Command::StartThread {
                    text,
                    project_id,
                    attachments,
                    context_records,
                    ..
                } => {
                    rebuilt.first_input
                        && text.as_deref().unwrap_or("") == rebuilt.text.as_str()
                        && *project_id == rebuilt.project_id
                        && same_sent_attachments(
                            attachments.as_deref().unwrap_or(&[]),
                            &rebuilt.attachments,
                        )
                        && context_records.as_deref().unwrap_or(&[])
                            == rebuilt.context_records.as_slice()
                }
                _ => false,
            };
        }
        true
    }
}

/// A resent send_input's attachments against the logged ones: the log holds the host's resolved
/// attachment (C5-36), so one the client named without its `blob` matches the logged blob.
fn same_sent_attachments(sent: &[ChatAttachment], logged: &[ChatAttachment]) -> bool {
    sent.len() == logged.len()
        && sent.iter().zip(logged).all(|(s, l)| {
            s.kind == l.kind
                && s.id == l.id
                && s.name == l.name
                && s.mime_type == l.mime_type
                && s.size_bytes == l.size_bytes
                && (s.blob.is_none() || s.blob == l.blob)
        })
}

/// Bounded LRU dedupe cache: evicts only the least recently used entries past capacity instead of
/// clearing the whole table at once.
#[derive(Debug)]
pub struct DedupeCache {
    entries: HashMap<String, (u64, DedupeEntry)>,
    starts: HashMap<String, (Option<std::time::Instant>, DedupeEntry)>,
    order: VecDeque<(String, u64)>,
    reads: HashMap<String, DedupeEntry>,
    read_order: VecDeque<String>,
    patch_provider_outcomes: HashMap<String, (bool, goat2_contracts::ProviderCodeMode)>,
    seq: u64,
    capacity: usize,
}

impl DedupeCache {
    pub fn new() -> Self {
        Self::with_capacity(DEDUPE_KEEP)
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            starts: HashMap::new(),
            order: VecDeque::new(),
            reads: HashMap::new(),
            read_order: VecDeque::new(),
            patch_provider_outcomes: HashMap::new(),
            seq: 0,
            capacity,
        }
    }

    pub fn get(&mut self, key: &str) -> Option<DedupeEntry> {
        if let Some((until, entry)) = self.starts.get(key) {
            if until.is_none_or(|until| until > std::time::Instant::now()) {
                return Some(entry.clone());
            }
            self.starts.remove(key);
        }
        if let Some(entry) = self.reads.get(key) {
            return Some(entry.clone());
        }
        let (entry_seq, entry) = self.entries.get_mut(key)?;
        self.seq = self.seq.wrapping_add(1);
        *entry_seq = self.seq;
        self.order.push_back((key.to_owned(), self.seq));
        let out = entry.clone();
        self.compact_order();
        Some(out)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.starts.contains_key(key) || self.entries.contains_key(key)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn insert(&mut self, key: String, entry: DedupeEntry) {
        if self.capacity == 0 {
            return;
        }
        if self.reads.remove(&key).is_some() {
            self.read_order.retain(|k| k != &key);
        }
        if let Some(start) = self.starts.get_mut(&key) {
            *start = (Some(std::time::Instant::now() + START_OUTCOME_TTL), entry);
            return;
        }
        self.seq = self.seq.wrapping_add(1);
        let seq = self.seq;
        self.entries.insert(key.clone(), (seq, entry));
        self.order.push_back((key, seq));
        self.evict_overflow();
        self.compact_order();
    }

    // Reserve before launching. Active starts never expire; completed starts are retained for
    // the full reconciliation window and are not displaced by unrelated cache traffic.
    pub fn reserve_start(&mut self, key: String, args: Value) -> bool {
        let now = std::time::Instant::now();
        self.starts
            .retain(|_, (until, _)| until.is_none_or(|until| until > now));
        if self.starts.len() >= self.capacity {
            return false;
        }
        self.starts.insert(
            key,
            (
                None,
                DedupeEntry {
                    args: Some(args),
                    rebuilt: None,
                    reply: Err(command_error(
                        Reason::UnknownOutcome,
                        "start outcome is unknown",
                    )),
                    rerun: false,
                },
            ),
        );
        true
    }

    fn insert_read(&mut self, key: String, entry: DedupeEntry) {
        if self.capacity == 0 {
            return;
        }
        if !self.reads.contains_key(&key) {
            while self.reads.len() >= self.capacity {
                if let Some(old) = self.read_order.pop_front() {
                    self.reads.remove(&old);
                } else {
                    break;
                }
            }
            self.read_order.push_back(key.clone());
        }
        self.reads.insert(key, entry);
    }

    pub fn insert_if_absent(&mut self, key: String, entry: DedupeEntry) {
        if !self.entries.contains_key(&key) {
            self.insert(key, entry);
        }
    }

    fn evict_overflow(&mut self) {
        while self.entries.len() > self.capacity {
            let Some((old_key, old_seq)) = self.order.pop_front() else {
                break;
            };
            if self
                .entries
                .get(&old_key)
                .is_some_and(|(cur, _)| *cur == old_seq)
            {
                self.entries.remove(&old_key);
                self.patch_provider_outcomes.remove(&old_key);
            }
        }
    }

    pub(crate) fn patch_provider_outcome(
        &self,
        key: &str,
    ) -> Option<(bool, goat2_contracts::ProviderCodeMode)> {
        self.patch_provider_outcomes.get(key).copied()
    }

    pub(crate) fn insert_patch_provider_outcome(
        &mut self,
        key: String,
        outcome: (bool, goat2_contracts::ProviderCodeMode),
    ) {
        if self.capacity > 0 {
            self.patch_provider_outcomes.insert(key, outcome);
        }
    }

    fn compact_order(&mut self) {
        let max_order = self.capacity.saturating_mul(2).max(16);
        if self.order.len() > max_order {
            let entries = &self.entries;
            self.order
                .retain(|(k, s)| entries.get(k).is_some_and(|(cur, _)| cur == s));
        }
    }
}

impl Default for DedupeCache {
    fn default() -> Self {
        Self::new()
    }
}

/// A command running without the command lock: its arguments and, once it answered, its reply.
pub(crate) struct InFlight {
    args: Value,
    reply: tokio::sync::watch::Receiver<Option<CommandReply>>,
}

const DEDUPE_KEEP: usize = 4096;
const START_OUTCOME_TTL: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// A command's refusal on its way to the dedupe: the wire error and whether it is a refusal of a
/// passing condition ([passing_refusal]). `passing` never reaches the wire.
#[derive(Debug, Clone)]
pub struct Refused {
    error: CommandError,
    passing: bool,
    reconcile_fork: bool,
}

impl Refused {
    /// A fork exists, but its parent notification needs reconciliation on retry.
    pub fn fork_reconcile(error: CommandError) -> Self {
        tracing::warn!(detail = %error.message, "fork parent reconciliation failed");
        let mut outcome = command_error(
            Reason::UnknownOutcome,
            "the fork effect may exist; retry with the same key to reconcile",
        );
        outcome.retryable = true;
        Self {
            error: outcome,
            passing: false,
            reconcile_fork: true,
        }
    }
    /// A refusal of a passing condition given before the command wrote or sent anything. Use it
    /// only where both hold (see [passing_refusal] for the sites).
    pub fn passing(reason: Reason, message: impl Into<String>) -> Self {
        Self {
            error: command_error(reason, message),
            passing: true,
            reconcile_fork: false,
        }
    }

    /// A passing refusal preserving an already-constructed wire error (e.g., pre-mutation
    /// validation/availability checks before any repository or remote change).
    pub(super) fn passing_error(error: CommandError) -> Self {
        Self {
            error,
            passing: true,
            reconcile_fork: false,
        }
    }

    /// The same refusal, replayed by the dedupe.
    fn cached(self) -> Self {
        Self {
            passing: false,
            reconcile_fork: false,
            ..self
        }
    }
}

/// Any other refusal is replayed (the safe default).
impl From<CommandError> for Refused {
    fn from(error: CommandError) -> Self {
        Self {
            error,
            passing: false,
            reconcile_fork: false,
        }
    }
}

impl From<Box<CommandError>> for Refused {
    fn from(error: Box<CommandError>) -> Self {
        Self::from(*error)
    }
}

impl From<Box<Refused>> for Refused {
    fn from(error: Box<Refused>) -> Self {
        *error
    }
}

/// An actor's refusal keeps its mark ([Refusal::passing]).
impl From<Refusal> for Refused {
    fn from(r: Refusal) -> Self {
        Self {
            error: command_error(r.code, r.message),
            passing: r.passing,
            reconcile_fork: false,
        }
    }
}

/// What [execute] answers before the dedupe keeps it.
pub type Executed = Result<CommandValue, Refused>;

/// Settings for a new thread.
pub struct NewThread {
    pub kind: ThreadKind,
    pub title: String,
    pub bot_id: Option<BotId>,
    pub parent: Option<ParentRef>,
    pub launched_by: Option<goat2_contracts::LaunchLineage>,
    /// Recorded as `thread.created` `botWorkKind` (see [bot_work_kind_for]).
    pub bot_work_kind: Option<goat2_contracts::BotWorkKind>,
    pub side_chat_of: Option<ThreadId>,
    pub engine: EngineConfig,
    /// The project the thread belongs to (C5-22 `start_thread` projectId).
    pub project_id: Option<goat2_contracts::ProjectId>,
}

/// Run one command with the dedupe rule.
#[derive(Debug, Clone)]
pub struct CallerRun {
    pub thread_id: ThreadId,
    pub run_id: goat2_contracts::RunId,
    pub process_generation: u64,
}

impl CallerRun {
    /// Whether the thread's published runtime still names this run as live: its active run, the
    /// same process generation, not stopping, not fenced. The actor's `caller_live` check for a
    /// caller on another thread, and the pre-check of [send_with_attachments]; for its own
    /// thread's caller the actor also checks its phase and its own fence flag.
    pub(super) fn published_live(&self, runtime: Option<&super::Runtime>) -> bool {
        runtime.is_some_and(|rt| {
            rt.active_run.as_ref() == Some(&self.run_id)
                && rt.process_generation == self.process_generation
                && !rt.stopping
                && rt.fenced.is_none()
        })
    }
}

/// Lane RP: an Add project frame (`browse_directory`, `open_project_folder`, `create_project`)
/// naming another machine goes to that machine over Pen 2 and never runs here; naming this machine it
/// runs as if it named none. The UI socket routes the same way before a frame reaches the core
/// (goat2-host-ws ws/remote_projects.rs); this covers every other caller of the command path.
type RoutedCommand<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>>;

#[inline(never)]
fn route_remote_projects<'a>(host: &'a Host, frame: &mut Command) -> Option<RoutedCommand<'a>> {
    let machine = goat2_host_peer::remote_projects::projects_machine(frame)?.clone();
    if crate::api::WsHost::this_machine(host).is_some_and(|local| local.node_id == machine.node_id)
    {
        goat2_host_peer::remote_projects::clear_projects_machine(frame);
        return None;
    }
    let frame = frame.clone();
    Some(Box::pin(async move {
        let value = Box::pin(crate::mcp::remote_dispatch::ui_remote_projects(
            host, &machine, frame,
        ))
        .await?;
        serde_json::from_value::<CommandValue>(value).map_err(|_| {
            command_error(
                Reason::Internal,
                "the other machine returned an invalid project result",
            )
        })
    }))
}

struct PreLockCommand {
    frame: Command,
    caller_run: Option<CallerRun>,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
    command_label: &'static str,
    arrived: tokio::time::Instant,
    key: String,
}

type PreLockOutcome = Result<Box<CommandReply>, Box<PreLockCommand>>;
type PreLockFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = PreLockOutcome> + Send + 'a>>;

#[inline(never)]
fn box_handle_merge_back_pre_lock<'a, 'b>(
    host: &'a Host,
    frame: Command,
    caller_run: Option<CallerRun>,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
    rest: &'b mut Option<LockedRest<'a>>,
) -> PreLockFuture<'b>
where
    'a: 'b,
{
    Box::pin(handle_merge_back_pre_lock(
        host,
        frame,
        caller_run,
        conn_id,
        conn_alive,
        restrict_workspace,
        rest,
    ))
}

/// The rest of a command that [locked_admission] admitted, run after its frame is gone.
type LockedRest<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>>;

/// The serialized command path in two frames. A debug build keeps every temporary of an async fn
/// in its stack frame: [locked_admission] (guards, dedupe, receipts, about 500 KiB from its many
/// 7.3 KB replies) returns before the command it admitted runs, so that frame never sits under the
/// command's own. One task, so task-locals (caller authority, send trace) still apply.
async fn handle_merge_back_locked(host: &Host, passed: Box<PreLockCommand>) -> CommandReply {
    let mut rest = None;
    let reply = box_locked_admission(host, passed, &mut rest).await;
    match rest {
        Some(rest) => rest.await,
        None => reply,
    }
}

#[inline(never)]
fn box_locked_admission<'a, 'b>(
    host: &'a Host,
    passed: Box<PreLockCommand>,
    rest: &'b mut Option<LockedRest<'a>>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'b>>
where
    'a: 'b,
{
    Box::pin(locked_admission(host, passed, rest))
}

/// Hands the rest of an admitted command to [handle_merge_back_locked]; its reply replaces this one.
fn hand_on<'a>(slot: &mut Option<LockedRest<'a>>, rest: LockedRest<'a>) -> Box<CommandReply> {
    *slot = Some(rest);
    Box::new(Ok(CommandValue::default()))
}

async fn locked_admission<'a>(
    host: &'a Host,
    passed: Box<PreLockCommand>,
    rest: &mut Option<LockedRest<'a>>,
) -> CommandReply {
    let PreLockCommand {
        frame,
        caller_run,
        conn_id,
        conn_alive,
        restrict_workspace,
        command_label,
        arrived,
        key,
    } = *passed;
    // Probe before taking either command fence or the global lock.
    if matches!(
        frame,
        Command::ChangeThread { .. } | Command::SendInput { .. }
    ) {
        warm_plan_probe(host, &frame).await;
    }
    // Serialize ChangeThread operations per thread without making other threads wait.
    let change_thread = match &frame {
        Command::ChangeThread { thread_id, .. } => Some(thread_id),
        Command::ResolveRequest {
            thread_id,
            request_id,
            ..
        } if crate::bot::escalation::is_request(request_id) => Some(thread_id),
        _ => None,
    };
    let change_fence = if let Some(thread_id) = change_thread {
        let lock = change_fence(host, thread_id);
        Some(lock.lock_owned().await)
    } else {
        None
    };
    crate::send_trace::mark("command_lock_wait");
    crate::send_trace::lock_holder_at_wait(host.inner.command_lock.holder());
    let mut guard = if crate::send_trace::current().is_some() {
        let waiting = host.inner.command_lock.lock(command_label);
        tokio::pin!(waiting);
        tokio::select! {
            guard = &mut waiting => guard,
            _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {
                crate::send_trace::slow_lock_holder(host.inner.command_lock.holder_snapshot());
                waiting.await
            }
        }
    } else {
        host.inner.command_lock.lock(command_label).await
    };
    crate::send_trace::mark("command_lock_acquired");
    let args = dedupe_args(&frame);
    // An approval is a one-shot decision, even if a client repeats the same command key. Check
    // the durable request before the generic command cache can replay a prior success.
    if let Command::ResolveRequest {
        thread_id,
        request_id,
        ..
    } = &frame
        && crate::bot::escalation::is_request(request_id)
        && !host.inner.store.fold(thread_id).is_some_and(|fold| {
            fold.open_requests
                .iter()
                .any(|request| request.request_id == *request_id)
        })
    {
        return Err(command_error(
            Reason::NotAllowed,
            "this approval is no longer open",
        ));
    }
    // Cached acknowledgements are valid only while the settings file still matches the host.
    if matches!(frame, Command::ClientSettingsUpdate { .. }) {
        host.inner
            .appearance
            .verify_client_disk()
            .map_err(|e| command_error(Reason::NotAvailable, e))?;
    }
    // execute_part is an exhaustive match and assigns every memory command to part 11.
    // Keep admission and completion serialized with other request IDs, but never hold the
    // global command lock while memory work runs. Detached execution keeps the reservation
    // alive when a client disconnects or times out during a spawn_blocking operation.
    if execute_part(&frame) == 11 {
        let fresh_read = matches!(frame, Command::MemoryTurnReceipt { .. });
        let admission = {
            let _sessions = host.inner.sessions.lock().expect("sessions");
            if host.is_shutting_down() {
                return Err(command_error(Reason::NotAvailable, "host is shutting down"));
            }
            match fork_admission(host, &key, &args, false) {
                RefreshAdmission::Reply(reply) => return *reply,
                RefreshAdmission::Wait(receiver) => (receiver, true),
                RefreshAdmission::Run(answered) => {
                    let receiver = answered.subscribe();
                    let task = spawn_memory_command_task(
                        host.clone(),
                        key.clone(),
                        args.clone(),
                        frame,
                        command_label,
                        fresh_read,
                        answered,
                    );
                    let mut tasks = host.inner.merge_tasks.lock().expect("merge tasks");
                    tasks.retain(|task| !task.is_finished());
                    tasks.push(task);
                    (receiver, false)
                }
            }
        };
        drop(guard);
        let (mut receiver, deduped) = admission;
        let reply = match receiver.wait_for(Option::is_some).await {
            Ok(reply) => reply.clone().expect("checked"),
            Err(_) => Err(command_error(
                Reason::UnknownOutcome,
                "memory command stopped",
            )),
        };
        return reply.map(|mut value| {
            if deduped {
                value.deduped = Some(true);
            }
            value
        });
    }
    let pull_receipt = matches!(&frame, Command::GitPull { .. });
    let checkout_receipt = matches!(&frame, Command::GitPreparePullRequestThread { .. });
    let git_receipt = checkout_receipt || pull_receipt;
    let client_settings_receipt = matches!(&frame, Command::ClientSettingsUpdate { .. });
    let pr_write = super::command_receipts::is_reserved_write(&frame);
    let durable = super::command_receipts::is_durable_receipt_command(&frame);
    // Stop must remain usable even if the durable key store is unavailable (fall back to memory
    // DedupeCache instead of disabling the Stop button).
    let receipt_best_effort = matches!(frame, Command::StopThread { .. });
    let fork_worktree = match &frame {
        Command::ForkThread { worktree, .. } => Some(worktree.is_some()),
        _ => None,
    };
    let checkout_running = git_receipt
        && host
            .inner
            .in_flight
            .lock()
            .expect("in flight")
            .contains_key(&key);
    if durable
        && !checkout_running
        && !(pr_write
            && host
                .inner
                .in_flight
                .lock()
                .expect("in flight")
                .contains_key(&key))
        && let Some(reply) =
            box_find_command_receipt(host, &key, &args, receipt_best_effort, fork_worktree).await
    {
        if client_settings_receipt {
            return replay_client_settings(host, *reply);
        }
        return *reply;
    }
    // Remote starts remain caller-owned so cancelling the caller drops the dial and releases
    // its in-flight entry. Local starts must continue after disconnect once a card may exist.
    if matches!(frame, Command::StartThread { machine: None, .. }) {
        let admission = {
            let _sessions = host.inner.sessions.lock().expect("sessions");
            let _admit = REFRESH_ADMISSION.lock().unwrap_or_else(|e| e.into_inner());
            let cached = host.inner.dedupe.lock().expect("dedupe").get(&key);
            let mut in_flight = host.inner.in_flight.lock().expect("in flight");
            if host.is_shutting_down()
                && !in_flight.contains_key(&key)
                && cached.as_ref().is_none_or(|entry| entry.rerun)
            {
                // Use the ordinary serialized command path without a detached reservation.
                // The engine admission fence still leaves the new card pending.
                None
            } else {
                Some(if let Some(running) = in_flight.get(&key) {
                    if running.args != args {
                        return Err(command_error(
                            Reason::IdempotencyConflict,
                            "clientRequestId was already used with different arguments",
                        ));
                    }
                    (running.reply.clone(), true)
                } else if let Some(entry) = cached {
                    if !entry.matches(&frame, &args) {
                        return Err(command_error(
                            Reason::IdempotencyConflict,
                            "clientRequestId was already used with different arguments",
                        ));
                    }
                    if !entry.rerun {
                        return entry.reply.map(|mut value| {
                            value.deduped = Some(true);
                            value
                        });
                    }
                    if let Some((until, _)) = host
                        .inner
                        .dedupe
                        .lock()
                        .expect("dedupe")
                        .starts
                        .get_mut(&key)
                    {
                        *until = None;
                    }
                    let (answered, receiver) = tokio::sync::watch::channel(None);
                    in_flight.insert(
                        key.clone(),
                        InFlight {
                            args: args.clone(),
                            reply: receiver.clone(),
                        },
                    );
                    spawn_detached_start(
                        host,
                        DetachedStart {
                            key: key.clone(),
                            args: args.clone(),
                            frame: frame.clone(),
                            arrived,
                            conn_id,
                            conn_alive: conn_alive.clone(),
                            answered,
                        },
                    );
                    (receiver, false)
                } else {
                    if !host
                        .inner
                        .dedupe
                        .lock()
                        .expect("dedupe")
                        .reserve_start(key.clone(), args.clone())
                    {
                        return Err(command_error(
                            Reason::NotAvailable,
                            "start reconciliation capacity is full",
                        ));
                    }
                    let (answered, receiver) = tokio::sync::watch::channel(None);
                    in_flight.insert(
                        key.clone(),
                        InFlight {
                            args: args.clone(),
                            reply: receiver.clone(),
                        },
                    );
                    spawn_detached_start(
                        host,
                        DetachedStart {
                            key: key.clone(),
                            args: args.clone(),
                            frame: frame.clone(),
                            arrived,
                            conn_id,
                            conn_alive: conn_alive.clone(),
                            answered,
                        },
                    );
                    (receiver, false)
                })
            }
        };
        if let Some((mut receiver, deduped)) = admission {
            drop(guard);
            let reply = match receiver.wait_for(Option::is_some).await {
                Ok(reply) => reply.clone().expect("checked"),
                Err(_) => Err(command_error(
                    Reason::UnknownOutcome,
                    "start command stopped",
                )),
            };
            return reply.map(|mut value| {
                if deduped {
                    value.deduped = Some(true);
                }
                value
            });
        }
    }
    if matches!(frame, Command::ForkThread { .. }) {
        loop {
            let claim = host
                .inner
                .fork_cleanup_claims
                .lock()
                .expect("fork cleanup claims")
                .get(&key)
                .cloned();
            let Some(mut claim) = claim else { break };
            #[cfg(test)]
            if let Some(ready) = crate::worktree::wiring::test_hooks::CLAIM_WAIT_READY
                .lock()
                .unwrap()
                .remove(&host.inner.opts.data_dir)
            {
                ready.notify_one();
            }
            drop(guard);
            claim.wait_for(|done| *done).await.map_err(|_| {
                command_error(Reason::Internal, "fork cleanup stopped before it finished")
            })?;
            guard = host.inner.command_lock.lock(command_label).await;
        }
        // Lock order: command_lock, REFRESH_ADMISSION, then dedupe/in_flight. Refresh never
        // takes command_lock; the synchronous admission drops its mutex before any await.
        let admission = fork_admission(host, &key, &args, false);
        drop(guard);
        let answered = match admission {
            RefreshAdmission::Reply(reply) => return *reply,
            RefreshAdmission::Wait(mut reply) => {
                let reply = match reply.wait_for(Option::is_some).await {
                    Ok(reply) => reply.clone().expect("checked"),
                    Err(_) => Err(command_error(
                        Reason::Internal,
                        "the command did not answer",
                    )),
                };
                return reply.map(|mut value| {
                    value.deduped = Some(true);
                    value
                });
            }
            RefreshAdmission::Run(answered) => answered,
        };
        return *hand_on(
            rest,
            Box::pin(async move {
                let mut finish = FinishInFlight {
                    host,
                    key: &key,
                    answered: Some(answered),
                    issue_write: false,
                    persist_unknown_on_drop: false,
                    unknown_on_drop: false,
                };
                let executed = box_execute(
                    host,
                    frame,
                    arrived,
                    conn_id,
                    conn_alive.as_ref(),
                    restrict_workspace,
                )
                .await;
                let rerun = passing_refusal(&executed)
                    || matches!(&executed, Err(refused) if refused.reconcile_fork);
                let mut reply = executed.map_err(|refused| refused.error);
                let _guard = host.inner.command_lock.lock(command_label).await;
                if !rerun
                    && box_record_command_receipt(host, &key, &args, reply.as_ref(), false)
                        .await
                        .is_err()
                {
                    reply = Err(command_error(
                        Reason::UnknownOutcome,
                        "command completed but its receipt could not be stored",
                    ));
                }
                {
                    let mut dedupe = host.inner.dedupe.lock().expect("dedupe");
                    dedupe.insert(
                        key.clone(),
                        DedupeEntry {
                            args: Some(args),
                            rebuilt: None,
                            reply: reply.clone(),
                            rerun,
                        },
                    );
                }
                finish.answer(reply.clone());
                reply
            }),
        );
    }
    let cached = host.inner.dedupe.lock().expect("dedupe").get(&key);
    if let Some(entry) = cached {
        if !entry.matches(&frame, &args) {
            return Err(command_error(
                Reason::IdempotencyConflict,
                "clientRequestId was already used with different arguments",
            ));
        }
        if !entry.rerun {
            if client_settings_receipt {
                return replay_client_settings(host, entry.reply);
            }
            return with_saved_path(entry.reply, &frame).map(|mut v| {
                v.deduped = Some(true);
                v
            });
        }
    }
    // The same key still running without the lock: its reply, once it has one (it is recorded
    // before the lock was let go, so a repeat never runs the command again).
    let running = host
        .inner
        .in_flight
        .lock()
        .expect("in flight")
        .get(&key)
        .map(|f| (f.args.clone(), f.reply.clone()));
    // stop_agents never shares a reply (C5-12): an identical repeat while the first still runs
    // runs too and re-reads; the first keeps the key's reservation until its dedupe entry does.
    let mut alongside = false;
    if let Some((running_args, mut reply)) = running {
        if running_args != args {
            return Err(command_error(
                Reason::IdempotencyConflict,
                "clientRequestId was already used with different arguments",
            ));
        }
        if matches!(frame, Command::StopAgents { .. }) {
            alongside = true;
        } else {
            drop(guard);
            let reply = match reply.wait_for(Option::is_some).await {
                Ok(reply) => reply.clone().expect("checked"),
                Err(_) => Err(command_error(
                    Reason::Internal,
                    "the command did not answer",
                )),
            };
            return reply.map(|mut v| {
                v.deduped = Some(true);
                v
            });
        }
    }
    // Poll these commands while holding admission so their actor message is enqueued in
    // command order. Once the actor is waiting, other threads must not wait for it.
    if matches!(
        frame,
        Command::ChangeThread { .. } | Command::SendInput { .. }
    ) && !is_remote_control(host, &frame)
    {
        return *hand_on(
            rest,
            Box::pin(async move {
                let (answered, mut receiver) = tokio::sync::watch::channel(None);
                host.inner.in_flight.lock().expect("in flight").insert(
                    key.clone(),
                    InFlight {
                        args: args.clone(),
                        reply: receiver.clone(),
                    },
                );
                let mut task = build_change_or_send_task(
                    host.clone(),
                    frame,
                    caller_run,
                    arrived,
                    conn_id,
                    conn_alive.clone(),
                    restrict_workspace,
                );
                let first = futures_util::poll!(task.as_mut());
                if let std::task::Poll::Ready(executed) = first {
                    let reply = remember(host, key.clone(), args, executed, false, false);
                    let mut finish = FinishInFlight {
                        host,
                        key: &key,
                        answered: Some(answered),
                        issue_write: false,
                        persist_unknown_on_drop: false,
                        unknown_on_drop: true,
                    };
                    finish.answer(reply.clone());
                    return reply;
                }
                let owned_host = host.clone();
                let task_key = key.clone();
                {
                    let _sessions = host.inner.sessions.lock().expect("sessions");
                    if host.is_shutting_down() {
                        let mut finish = FinishInFlight {
                            host,
                            key: &key,
                            answered: Some(answered),
                            issue_write: false,
                            persist_unknown_on_drop: false,
                            unknown_on_drop: true,
                        };
                        let reply = Err(command_error(
                            Reason::UnknownOutcome,
                            "host is shutting down",
                        ));
                        finish.answer(reply.clone());
                        return reply;
                    }
                    let task = spawn_change_or_send_task(
                        owned_host,
                        task_key,
                        args,
                        command_label,
                        change_fence,
                        answered,
                        task,
                    );
                    let mut tasks = host.inner.merge_tasks.lock().expect("merge tasks");
                    tasks.retain(|task| !task.is_finished());
                    tasks.push(task);
                }
                drop(guard);
                match receiver.wait_for(Option::is_some).await {
                    Ok(reply) => reply.clone().expect("checked"),
                    Err(_) => Err(command_error(
                        Reason::UnknownOutcome,
                        "thread command stopped",
                    )),
                }
            }),
        );
    }
    // A take over is state-free and repeatable (lane P3-V stage 0): the key is reserved with its
    // arguments for conflict checks, but the reply is never replayed, so each call checks the
    // request again (a repeat after it closed says so).
    // create_phone_invite keeps no secret for a replay (lane C P1 on bf038bb): the key is reserved with the fixed
    // invite_already_created refusal BEFORE the invite is made, so a repeat, concurrent or later, gets that refusal
    // and never the QR; only this first call answers the QR. A refusal from making the invite replaces the
    // reservation (passing ones rerun).
    let invite_early = matches!(frame, Command::MachineInviteCreate { .. })
        || (matches!(frame, Command::CreatePhoneInvite { .. })
            && host.inner.mesh.phones().get().is_some());
    if invite_early {
        host.inner.dedupe.lock().expect("dedupe").insert(
            key.clone(),
            DedupeEntry {
                args: Some(args.clone()),
                rebuilt: None,
                reply: Err(command_error(
                    Reason::InviteAlreadyCreated,
                    "an invite was already made for this request",
                )),
                rerun: false,
            },
        );
        drop(guard);
        let refused = match frame {
            Command::CreatePhoneInvite { .. } => {
                if let Some(phones) = host.inner.mesh.phones().get().cloned() {
                    match phones.create_invite().await {
                        Ok(invite) => {
                            tracing::info!(invite = %invite.invite_id, "phone invite made for the local UI");
                            return Ok(CommandValue {
                                phone_invite: Some(invite),
                                ..CommandValue::default()
                            });
                        }
                        Err(e) => invite_refusal(e),
                    }
                } else {
                    Refused::passing(
                        Reason::NotAvailable,
                        "phones are not available on this host",
                    )
                }
            }
            Command::MachineInviteCreate { .. } => {
                match crate::machine_invite::create_invite(&host.inner.opts.data_dir).await {
                    Ok(invite) => {
                        return Ok(CommandValue {
                            machine_invite: Some(Box::new(invite)),
                            ..CommandValue::default()
                        });
                    }
                    Err(crate::machine_invite::MachineInviteError::Unavailable(m)) => {
                        Refused::passing(Reason::NotAvailable, m)
                    }
                    Err(crate::machine_invite::MachineInviteError::Refused(m)) => {
                        command_error(Reason::InvalidRequest, m).into()
                    }
                }
            }
            _ => unreachable!(),
        };
        let _guard = host.inner.command_lock.lock(command_label).await;
        let reply: CommandReply = Err(refused.error.clone());
        host.inner.dedupe.lock().expect("dedupe").insert(
            key,
            DedupeEntry {
                args: Some(args),
                rebuilt: None,
                reply: reply.clone(),
                rerun: refused.passing,
            },
        );
        return reply;
    }
    if let Command::HandoffTakeOver {
        thread_id,
        request_id,
        ..
    } = &frame
    {
        let thread_id = thread_id.clone();
        let request_id = request_id.clone();
        {
            let mut dedupe = host.inner.dedupe.lock().expect("dedupe");
            // Only a new reservation may evict: an identical repeat never changes eviction order
            // beyond the LRU touch above. Reserve before releasing command_lock so a concurrent
            // call with the same key and different arguments is still refused as a conflict.
            dedupe.insert_if_absent(
                key,
                DedupeEntry {
                    args: Some(args),
                    rebuilt: None,
                    reply: Err(command_error(
                        Reason::NotAvailable,
                        "handoff take over reservation",
                    )),
                    rerun: true,
                },
            );
        }
        drop(guard);
        return handoff_take_over(host, &thread_id, &request_id).await;
    }
    // Reserve uncertain outcomes durably before any Git or forge mutation.
    if git_receipt || pr_write || client_settings_receipt {
        let key_host = host.clone();
        let keys = tokio::task::spawn_blocking(move || key_host.keys())
            .await
            .map_err(|_| {
                command_error(Reason::NotAvailable, "command receipt store unavailable")
            })?;
        if git_receipt || client_settings_receipt {
            let reserved = if client_settings_receipt {
                super::command_receipts::reserve_client_settings(&keys, &key, &args).await
            } else if pull_receipt {
                super::command_receipts::reserve_git_pull(&keys, &key, &args).await
            } else {
                super::command_receipts::reserve_checkout(&keys, &key, &args).await
            };
            match reserved.map_err(|_| {
                command_error(Reason::NotAvailable, "command receipt store unavailable")
            })? {
                super::command_receipts::CheckoutReservation::Fresh => {}
                super::command_receipts::CheckoutReservation::Conflict => {
                    return Err(command_error(
                        Reason::IdempotencyConflict,
                        "clientRequestId was already used with different arguments",
                    ));
                }
                super::command_receipts::CheckoutReservation::Replay(reply) => return *reply,
            }
        } else {
            match super::command_receipts::reserve_pr_write(&keys, &key, &args).await {
                Ok(None) => {}
                Ok(Some(super::command_receipts::Found::Conflict)) => {
                    return Err(command_error(
                        Reason::IdempotencyConflict,
                        "clientRequestId was already used with different arguments",
                    ));
                }
                Ok(Some(super::command_receipts::Found::Replay(reply))) => return *reply,
                Err(()) => {
                    return Err(command_error(
                        Reason::NotAvailable,
                        "command receipt store unavailable",
                    ));
                }
            }
        }
    }
    // External work runs outside the lock so other commands can proceed.
    if matches!(frame, Command::GitRunAction { .. })
        && !crate::forge::git_actions::progress::admission_allowed()
    {
        return Err(command_error(
            Reason::NotAllowed,
            "peer authorization revoked before command admission",
        ));
    }
    let remote_control = is_remote_control(host, &frame);
    let unlocked = remote_control
        || matches!(
            frame,
            Command::FleetUpdateCheck { .. }
            | Command::IdentityRead { .. }
            | Command::IdentitySet { .. }
            // Commits through the Pool record's leader (a quorum round trip): never under the command lock.
            | Command::PoolPrimarySet { .. }
            // Reads Tailscale, Pen (up to 5 s) and probes devices (1.5 s each): never under the command lock.
            | Command::TailnetPeersList { .. }
            // A code join waits on another machine and its person (up to 10 minutes): never under the command lock.
            | Command::CodeJoinStart { .. }
            | Command::CodeJoinFinish { .. }
            | Command::CodeJoinAnswer { .. }
            | Command::AccountJoinAnswer { .. }
            | Command::MachineJoinInvite { .. }
            // Waits minutes on OpenCodex Children (P1-03.1); FleetUpdater runs one sync at a time itself.
            // lan_lease changes the in-memory switch only (docs/design/pen-lan-off.md rule 4 B).
            | Command::LanLease { .. }
            | Command::OpencodexSync { .. }
            | Command::SearchAcpRegistry { .. }
            | Command::PrepareAcpRegistryAgent { .. }
            // Starts the agent and waits up to 25 s for its session/list: never under the command lock.
            | Command::ListAcpRegistrySessions { .. }
            | Command::RescanGlobalSkills { .. }
            | Command::TerminalOpenTui { .. }
            | Command::WorkspaceWriteFile { .. }
            | Command::WorkspaceCreateDirectory { .. }
            | Command::CreateDirectory { .. }
            | Command::GetTurnItem { .. }
            | Command::CreateAssetUrl { .. }
            // Waits up to stop_agents_wait for runs to end: never under the command lock.
            | Command::StopAgents { .. }
            // git, a snapshot and a folder move (P5-W): never under the command lock.
            | Command::RemoveWorktree { .. }
            | Command::CleanWorktreeBuildArtifacts { .. }
            | Command::RestoreThreadWorkspace { .. }
            | Command::HandoffWorktree { .. }
            | Command::ChangeThreadWorkspace { .. }
            | Command::RevertCheckpoint { .. }
            // Local Git commit/push/create-PR & branch ops (P3-G): serialized per-repo, never under the command lock.
            | Command::GitRunAction { .. }
            | Command::GitPull { .. }
            | Command::IssueWrite { .. }
            | Command::PullRequestRunAction { .. }
            | Command::PullRequestUpdate { .. }
            | Command::PullRequestComment { .. }
            | Command::PullRequestUpdateComment { .. }
            | Command::PullRequestSubmitReview { .. }
            | Command::PullRequestReplyThread { .. }
            | Command::PullRequestSetThreadResolution { .. }
            | Command::PullRequestSetReaction { .. }
            | Command::PullRequestSetFileViewed { .. }
            | Command::PullRequestRequestReviewers { .. }
            | Command::PullRequestSetLabels { .. }
            | Command::PullRequestSetMilestone { .. }
            | Command::PullRequestSetAssignees { .. }
            | Command::GitCreateBranch { .. }
            | Command::GitCheckoutBranch { .. }
            | Command::GitPreparePullRequestThread { .. }
            | Command::GitInit { .. }
            | Command::GitApplyPatch { .. }
            | Command::PublishRepository { .. }
            | Command::GitDeleteBranch { .. }
            | Command::LinkThreadPullRequest { .. }
            | Command::UnlinkThreadPullRequest { .. }
            | Command::WatchThreadPullRequest { .. }
            | Command::RunStorageCleanup { .. }
            | Command::RespondWorktreeCleanupPreview { .. }
            // Downloads and verifies the pinned driver (up to minutes on a slow link); the install
            // runs one at a time on its own lock, never under the command lock.
            | Command::ComputerUseInstallDriver { .. }
            // Pen 2 remote machine open/interest may dial a remote peer: never under the command lock.
            | Command::OpenMachine { .. }
            | Command::RetryMachine { .. }
            | Command::SetMachineInterest { .. }
            | Command::SetMachineEnabled { .. }
            | Command::StartThread { machine: Some(_), .. }
        );
    let (guard, answered) = if alongside {
        // Not registered: the first call's entry stays the one repeats see.
        drop(guard);
        (None, None)
    } else if unlocked {
        if matches!(
            frame,
            Command::StartThread {
                machine: Some(_),
                ..
            }
        ) {
            reserve_remote_start(host, &key, &args);
        }
        let (answered, reply) = tokio::sync::watch::channel(None);
        host.inner.in_flight.lock().expect("in flight").insert(
            key.clone(),
            InFlight {
                args: args.clone(),
                reply,
            },
        );
        drop(guard);
        (None, Some(answered))
    } else {
        (Some(guard), None)
    };
    *hand_on(
        rest,
        Box::pin(async move {
            let _change_fence = change_fence;
            // Answered even when this caller goes away mid-run, so a waiting repeat never hangs.
            let issue_mutation =
                matches!(&frame, Command::IssueWrite { input, .. } if input.is_mutation());
            let mut finish = FinishInFlight {
                host,
                key: &key,
                answered,
                issue_write: issue_mutation,
                persist_unknown_on_drop: issue_mutation
                    || matches!(
                        &frame,
                        Command::PullRequestRunAction { .. }
                            // A dropped caller leaves the removal running under its lease (P5-09).
                            | Command::CleanWorktreeBuildArtifacts { .. }
                            | Command::PullRequestUpdate { .. }
                            | Command::PullRequestComment { .. }
                            | Command::PullRequestUpdateComment { .. }
                            | Command::PullRequestSubmitReview { .. }
                            | Command::PullRequestReplyThread { .. }
                            | Command::PullRequestSetThreadResolution { .. }
                            | Command::PullRequestSetReaction { .. }
                            | Command::PullRequestSetFileViewed { .. }
                            | Command::PullRequestRequestReviewers { .. }
                            | Command::PullRequestSetLabels { .. }
                            | Command::PullRequestSetMilestone { .. }
                            | Command::PullRequestSetAssignees { .. }
                    ),
                unknown_on_drop: remote_control
                    || issue_mutation
                    || matches!(
                        frame,
                        Command::GitRunAction { .. }
                            | Command::PullRequestRunAction { .. }
                            | Command::PullRequestUpdate { .. }
                            | Command::PullRequestComment { .. }
                            | Command::PullRequestUpdateComment { .. }
                            | Command::PullRequestSubmitReview { .. }
                            | Command::PullRequestReplyThread { .. }
                            | Command::PullRequestSetThreadResolution { .. }
                            | Command::PullRequestSetReaction { .. }
                            | Command::PullRequestSetFileViewed { .. }
                            | Command::PullRequestRequestReviewers { .. }
                            | Command::PullRequestSetLabels { .. }
                            | Command::PullRequestSetMilestone { .. }
                            | Command::PullRequestSetAssignees { .. }
                            | Command::GitPull { .. }
                            | Command::GitCreateBranch { .. }
                            | Command::GitCheckoutBranch { .. }
                            | Command::GitPreparePullRequestThread { .. }
                            | Command::GitInit { .. }
                            | Command::GitApplyPatch { .. }
                            | Command::PublishRepository { .. }
                            | Command::GitDeleteBranch { .. }
                            | Command::StartThread {
                                machine: Some(_),
                                ..
                            }
                    ),
            };
            // A file save's cached reply keeps no path; a replay rebuilds it from the retry's own arguments
            // (lane C review on be147f7).
            let pathless_cache = matches!(
                frame,
                Command::WorkspaceWriteFile { .. }
                    | Command::WorkspaceCreateDirectory { .. }
                    | Command::CreateDirectory { .. }
            );
            // A detail read (get_turn_item) keeps only its key and arguments: its reply can be 256 KiB or
            // more and a later repeat must read again (a session may have started), as handoff_take_over
            // (lane E review on 92d40ef).
            // stop_agents is never replayed either (C5-12): a repeat re-reads the state, and its run
            // fence means it never stops a later run.
            let read_only = matches!(
                frame,
                Command::GetTurnItem { .. }
            | Command::CreateAssetUrl { .. }
            | Command::StopAgents { .. }
            | Command::BrowseDirectory { .. }
            | Command::ListBotNotes { .. }
            | Command::ListBotProposals { .. }
            | Command::ListBotWork { .. }
            | Command::SearchAcpRegistry { .. }
            | Command::ComputerUsePermissions { .. }
            // ssh_hosts_list reads ~/.ssh again on every call (lane goat2_ssh_fleet_connect review R1 P2).
            | Command::SshHostsList { .. }
            // identity_read reads Pen and Tailscale again on every call (first run polls it after a save).
            | Command::IdentityRead { .. }
            // tailnet_peers_list reads Tailscale and asks the devices again on every call.
            | Command::TailnetPeersList { .. }
            // A code join is a live session with Pen: a repeat starts or ends that session again, never a replay.
            | Command::CodeJoinStart { .. }
            | Command::CodeJoinFinish { .. }
            // Joining with an invite token talks to Pen directly: never replay a stale result.
            | Command::MachineJoinInvite { .. }
            // A lease renewal is a fresh lease each time (rule 4 B), never a replay.
            | Command::LanLease { .. }
            );
            // MCP thread.send_attachments: the person's send_input arm, with the calling run checked by the
            // thread's actor when it admits the input (see [send_with_attachments]).
            #[cfg(any(test, feature = "test-support"))]
            if matches!(frame, Command::FleetUpdateCheck { .. }) {
                pause_test_memory(&key).await;
            }
            let executed = if remote_control && caller_run.is_none() {
                box_remote_control_command(host, frame, false).await
            } else {
                match caller_run {
                    Some(caller) if matches!(frame, Command::SendInput { .. }) => {
                        box_execute_send_for(host, frame, caller).await
                    }
                    _ => {
                        box_execute(
                            host,
                            frame,
                            arrived,
                            conn_id,
                            conn_alive.as_ref(),
                            restrict_workspace,
                        )
                        .await
                    }
                }
            };
            let _guard = match guard {
                Some(guard) => guard,
                None => host.inner.command_lock.lock(command_label).await,
            };
            let executed = if git_receipt || client_settings_receipt {
                let reply_ref = match &executed {
                    Ok(v) => Ok(v),
                    Err(r) => Err(&r.error),
                };
                let key_host = host.clone();
                let keys = tokio::task::spawn_blocking(move || key_host.keys()).await;
                let stored = match keys {
                    Ok(keys) => {
                        if client_settings_receipt {
                            super::command_receipts::finish_client_settings(
                                &keys, &key, &args, reply_ref,
                            )
                            .await
                        } else if pull_receipt {
                            super::command_receipts::finish_git_pull(&keys, &key, &args, reply_ref)
                                .await
                        } else {
                            super::command_receipts::finish_checkout(&keys, &key, &args, reply_ref)
                                .await
                        }
                    }
                    Err(_) => Err(()),
                };
                if stored.is_err() {
                    Err(command_error(Reason::UnknownOutcome, if client_settings_receipt {
                "Client settings may have changed; the outcome could not be recorded. Check settings before using a new request."
            } else {
                "The Git operation may have changed the repository; its outcome could not be recorded. Check the repository before using a new request."
            }).into())
                } else {
                    executed.map_err(Refused::cached)
                }
            } else if durable && !passing_refusal(&executed) {
                let reply_ref = match &executed {
                    Ok(v) => Ok(v),
                    Err(r) => Err(&r.error),
                };
                let recorded = if pr_write {
                    let key_host = host.clone();
                    match tokio::task::spawn_blocking(move || key_host.keys()).await {
                        Ok(keys) => {
                            super::command_receipts::finish_pr_write(&keys, &key, &args, reply_ref)
                                .await
                        }
                        Err(_) => Err(()),
                    }
                } else {
                    box_record_command_receipt(host, &key, &args, reply_ref, receipt_best_effort)
                        .await
                };
                if recorded.is_err() {
                    Err(command_error(
                        Reason::UnknownOutcome,
                        if pr_write {
                            super::command_receipts::unknown_write_message(&args)
                        } else {
                            "command completed but its receipt could not be stored"
                        },
                    )
                    .into())
                } else {
                    executed
                }
            } else {
                executed
            };
            let reply = remember(host, key.clone(), args, executed, pathless_cache, read_only);
            finish.answer(reply.clone());
            reply
        }),
    )
}

struct DetachedStart {
    key: String,
    args: Value,
    frame: Command,
    arrived: tokio::time::Instant,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    answered: tokio::sync::watch::Sender<Option<CommandReply>>,
}

enum RefreshAdmission {
    Reply(Box<CommandReply>),
    Wait(tokio::sync::watch::Receiver<Option<CommandReply>>),
    Run(tokio::sync::watch::Sender<Option<CommandReply>>),
}

/// Ends an in-flight entry: with the reply, or (dropped unanswered) with an error for waiters.
struct FinishInFlight<'a> {
    host: &'a Host,
    key: &'a str,
    answered: Option<tokio::sync::watch::Sender<Option<CommandReply>>>,
    issue_write: bool,
    persist_unknown_on_drop: bool,
    unknown_on_drop: bool,
}

impl FinishInFlight<'_> {
    fn answer(&mut self, reply: CommandReply) {
        if let Some(answered) = self.answered.take() {
            self.host
                .inner
                .in_flight
                .lock()
                .expect("in flight")
                .remove(self.key);
            let _ = answered.send(Some(reply));
        }
    }
}

impl Drop for FinishInFlight<'_> {
    fn drop(&mut self) {
        if self.persist_unknown_on_drop && self.answered.is_some() {
            // Keep the in-flight entry until a command-lock turn has passed: a concurrent retry
            // may already have read the cache and still needs to find this reservation.
            let cleaning = self
                .host
                .inner
                .in_flight
                .lock()
                .expect("in flight")
                .get(self.key)
                .is_some_and(|e| {
                    e.args.get("type").and_then(Value::as_str)
                        == Some("clean_worktree_build_artifacts")
                });
            let mut error = command_error(
                Reason::UnknownOutcome,
                if cleaning {
                    "Build output may have been removed. Refresh the worktree list before trying again."
                } else if self.issue_write {
                    "The change may have been applied. Check the issue before trying again."
                } else {
                    "The change may have been applied. Check the pull request before trying again."
                },
            );
            error.retryable = false;
            {
                let mut dedupe = self.host.inner.dedupe.lock().expect("dedupe");
                let in_flight = self.host.inner.in_flight.lock().expect("in flight");
                if let Some(entry) = in_flight.get(self.key) {
                    dedupe.insert(
                        self.key.to_owned(),
                        DedupeEntry {
                            args: Some(entry.args.clone()),
                            rebuilt: None,
                            reply: Err(error.clone()),
                            rerun: false,
                        },
                    );
                }
            }
            if let Some(answered) = self.answered.take() {
                let _ = answered.send(Some(Err(error)));
            }
            let host = self.host.clone();
            let key = self.key.to_owned();
            tokio::spawn(async move {
                let _guard = host.inner.command_lock.lock("pr_write_cancelled").await;
                host.inner.in_flight.lock().expect("in flight").remove(&key);
            });
            return;
        }
        self.answer(Err(command_error(
            if self.unknown_on_drop {
                Reason::UnknownOutcome
            } else {
                Reason::Internal
            },
            "the command stopped before it answered",
        )));
    }
}

fn thread_value(id: &ThreadId) -> CommandValue {
    CommandValue {
        thread_id: Some(id.clone()),
        ..Default::default()
    }
}

/// Runs one command. The arms live in part functions (execute_0 to execute_10), each built in its own frame and
/// boxed ([execute_part]): a debug build keeps every temporary of a function in its stack frame, so the
/// single match these arms were (about 860 KiB of frame, measured) pushed 2 MiB test threads near
/// their limit; now a command pays only its own part's frame. A new Command needs an arm in one
/// execute_N and the same N in [execute_part], which lists every variant (no wildcard), so a new
/// variant is a compile error there until it is placed.
async fn execute(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
    conn_id: u64,
    conn_alive: Option<&Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> Executed {
    let part = execute_part(&frame);
    execute_boxed(
        part,
        host,
        frame,
        arrived,
        conn_id,
        conn_alive,
        restrict_workspace,
    )
    .await
}

/// The part of [execute] that holds this command's arms.
pub fn execute_part(frame: &Command) -> u8 {
    match frame {
        Command::ForgetMachine { .. }
        | Command::ForkThread { .. }
        | Command::TrustMachine { .. }
        | Command::WorkspaceWriteFile { .. }
        | Command::WorkspaceCreateDirectory { .. }
        | Command::CreateDirectory { .. } => 0,
        Command::OpenMachine { .. }
        | Command::RetryMachine { .. }
        | Command::LocateThread { .. }
        | Command::GetMachineNewThreadOptions { .. }
        | Command::SetMachineInterest { .. }
        | Command::SetMachineEnabled { .. }
        | Command::StartThread { .. } => 1,
        Command::AnswerPhonePairing { .. }
        | Command::BrowseDirectory { .. }
        | Command::CancelPhoneInvite { .. }
        | Command::ComputerUsePermissions { .. }
        | Command::ListComputerUseApps { .. }
        | Command::DeviceSettings { .. }
        | Command::FleetRouting { .. }
        | Command::ListBots { .. }
        | Command::ListDesktopApps { .. }
        | Command::RevokeComputerUseApp { .. }
        | Command::StopComputerUse { .. }
        | Command::ResumeComputerUse { .. }
        | Command::ComputerUseInstallDriver { .. }
        | Command::CreateAttachmentUploadUrl { .. }
        | Command::CreatePhoneInvite { .. }
        | Command::GetThreadWorkspaceStatus { .. }
        | Command::ListWorktrees { .. }
        | Command::RemoveWorktree { .. }
        | Command::CleanWorktreeBuildArtifacts { .. }
        | Command::RemovePhones { .. }
        | Command::RespondWorktreeCleanupPreview { .. }
        | Command::RestoreThreadWorkspace { .. }
        | Command::RevertCheckpoint { .. }
        | Command::RunStorageCleanup { .. }
        | Command::TerminalOpenTui { .. } => 2,
        Command::ResumeQueue { .. }
        | Command::SendInput { .. }
        | Command::StopAgents { .. }
        | Command::StopThread { .. }
        | Command::StopHeldTurn { .. }
        | Command::GoalControl { .. } => 3,
        Command::ArchiveThread { .. }
        | Command::DeleteThread { .. }
        | Command::ListDeleteReceipts { .. }
        | Command::RestoreDeletedThread { .. }
        | Command::PurgeDeleteReceipt { .. }
        | Command::PinThread { .. }
        | Command::RegenerateThreadTitle { .. }
        | Command::ReorderPinnedThread { .. }
        | Command::ResolveRequest { .. }
        | Command::SetAutoSettle { .. }
        | Command::SettleThread { .. }
        | Command::SnoozeThread { .. }
        | Command::UnpinThread { .. }
        | Command::UnsettleThread { .. }
        | Command::UnsnoozeThread { .. } => 4,
        Command::CancelQueued { .. }
        | Command::ChangeThread { .. }
        | Command::EditQueued { .. }
        | Command::PromoteToSteer { .. }
        | Command::RenameThread { .. }
        | Command::ReorderQueued { .. } => 5,
        Command::ArchiveBot { .. }
        | Command::CreateBot { .. }
        | Command::DeleteBot { .. }
        | Command::ResetBotMemory { .. }
        | Command::DeleteProviderInstance { .. }
        | Command::ListBotNotes { .. }
        | Command::ListBotProposals { .. }
        | Command::ResolveBotProposal { .. }
        | Command::RefreshProviders { .. }
        | Command::RestoreBot { .. }
        | Command::BotChatTab { .. }
        | Command::SetProviderInstance { .. }
        | Command::UpdateBot { .. }
        | Command::WorkStallWait { .. }
        | Command::WorkStallStop { .. }
        | Command::ListBotWork { .. }
        | Command::WriteBotNotes { .. } => 6,
        Command::AcceptAcpRegistryUrlAuth { .. }
        | Command::PrepareAcpRegistryAgent { .. }
        | Command::ListAcpRegistrySessions { .. }
        | Command::ProviderAuthCancel { .. }
        | Command::ProviderAuthLogout { .. }
        | Command::ProviderAuthRespond { .. }
        | Command::ProviderAuthStart { .. }
        | Command::ProviderInstallCancel { .. }
        | Command::ProviderInstallStart { .. }
        | Command::ProviderAuthComplete { .. }
        | Command::ProviderInstallRemove { .. }
        | Command::UpdateProvider { .. }
        | Command::UninstallAcpRegistryManagedBinary { .. }
        | Command::SearchAcpRegistry { .. } => 7,
        Command::ChangeThreadWorkspace { .. }
        | Command::CreateAssetUrl { .. }
        | Command::ArtifactList { .. }
        | Command::ArtifactGet { .. }
        | Command::ArtifactReadText { .. }
        | Command::ArtifactCreate { .. }
        | Command::ArtifactPromote { .. }
        | Command::ArtifactRestore { .. }
        | Command::ArtifactDelete { .. }
        | Command::ArtifactRename { .. }
        | Command::ArtifactUpdate { .. }
        | Command::ArtifactSetStarred { .. }
        | Command::ArtifactSaveToWorkspace { .. }
        | Command::ArtifactSetPinned { .. }
        | Command::ArtifactRenderOpen { .. }
        | Command::NativeAppIconUrl { .. }
        | Command::SurfaceIconUrl { .. }
        | Command::CreateProject { .. }
        | Command::CloneProject { .. }
        | Command::CancelProjectClone { .. }
        | Command::DeleteProject { .. }
        | Command::GetTurnItem { .. }
        | Command::HandoffWorktree { .. }
        | Command::MarkRead { .. }
        | Command::OpenProjectFolder { .. }
        | Command::RetryThread { .. }
        | Command::ClearSession { .. }
        | Command::ApproveWorktreeScript { .. }
        | Command::UpdateProject { .. } => 8,
        Command::ClientSettingsUpdate { .. }
        | Command::RemoveMcpServer { .. }
        | Command::PatchMcpServer { .. }
        | Command::RescanGlobalSkills { .. }
        | Command::UpdateSettings { .. }
        | Command::UpsertMcpServer { .. } => 9,
        Command::GitRunAction { .. } => 14,
        Command::IssueWrite { .. }
        | Command::PullRequestRunAction { .. }
        | Command::PullRequestUpdate { .. }
        | Command::PullRequestComment { .. }
        | Command::PullRequestUpdateComment { .. }
        | Command::PullRequestSubmitReview { .. }
        | Command::PullRequestReplyThread { .. }
        | Command::PullRequestSetThreadResolution { .. }
        | Command::PullRequestSetReaction { .. }
        | Command::PullRequestSetFileViewed { .. }
        | Command::PullRequestRequestReviewers { .. }
        | Command::PullRequestSetMilestone { .. }
        | Command::PullRequestSetAssignees { .. }
        | Command::PullRequestSetLabels { .. } => 15,
        Command::RemoveGlobalSkill { .. }
        | Command::SubscribeFleet { .. }
        | Command::SubscribeFleetSummary { .. }
        | Command::SubscribeFleetUsage { .. }
        | Command::SubscribePhones { .. }
        | Command::SubscribeStorageCleanup { .. }
        | Command::SubscribeArtifacts { .. }
        | Command::SubscribeProviders { .. }
        | Command::SubscribeInbox { .. }
        | Command::SubscribeAttention { .. }
        | Command::SubscribeSettings { .. }
        | Command::SubscribeUsage { .. }
        | Command::SubscribePreviewFrames { .. }
        | Command::LiveViewTakeControl { .. }
        | Command::LiveViewReleaseControl { .. }
        | Command::LiveViewInput { .. }
        | Command::LiveViewNavigate { .. }
        | Command::LiveViewRemoteGuard { .. }
        | Command::QueryUsage { .. }
        | Command::ClientSettingsGet { .. }
        | Command::KeybindingsGet { .. }
        | Command::MeasureStorage { .. }
        | Command::KeybindingsSave { .. }
        | Command::ReadAppearance { .. }
        | Command::UpdateAppearance { .. }
        | Command::SubscribeProjectClones { .. }
        | Command::SubscribeProjects { .. }
        | Command::SubscribeHostStatus { .. }
        | Command::SubscribeMemory { .. }
        | Command::AnswerSecretRequest { .. }
        | Command::ListSecrets { .. }
        | Command::CreateSecret { .. }
        | Command::RotateSecret { .. }
        | Command::RevokeSecret { .. }
        | Command::SlackChannel { .. }
        | Command::BotChannel { .. }
        | Command::ProactiveAction { .. }
        | Command::McpAppRequest { .. }
        | Command::SubscribeCards { .. }
        | Command::SetPush { .. }
        | Command::SubscribeThread { .. }
        | Command::Unsubscribe { .. }
        | Command::ReadPage { .. }
        | Command::ResyncItem { .. }
        | Command::VcsCommits { .. }
        | Command::VcsDiff { .. }
        | Command::VcsPatch { .. }
        | Command::VcsDiffFileContents { .. }
        | Command::TerminalOpen { .. }
        | Command::TerminalList { .. }
        | Command::TerminalClose { .. }
        | Command::TerminalClear { .. }
        | Command::TerminalRestart { .. }
        | Command::ListRefs { .. }
        | Command::GitStatus { .. }
        | Command::GitPull { .. }
        | Command::GitCreateBranch { .. }
        | Command::GitCheckoutBranch { .. }
        | Command::GitPreparePullRequestThread { .. }
        | Command::GitInit { .. }
        | Command::GitApplyPatch { .. }
        | Command::PublishRepository { .. }
        | Command::GitDeleteBranch { .. }
        | Command::ForgeProviders { .. }
        | Command::ForgeGithubApp { .. }
        | Command::PullRequestList { .. }
        | Command::PullRequestSearch { .. }
        | Command::PullRequestGet { .. }
        | Command::PullRequestCapabilities { .. }
        | Command::PullRequestReviewerCandidates { .. }
        | Command::PullRequestLabelCandidates { .. }
        | Command::PullRequestBaseCandidates { .. }
        | Command::PullRequestMilestoneCandidates { .. }
        | Command::PullRequestAssigneeCandidates { .. }
        | Command::PullRequestCheckLog { .. }
        | Command::IssueGet { .. }
        | Command::IssueComments { .. }
        | Command::IssueSearch { .. }
        | Command::PullRequestWorkflowRuns { .. }
        | Command::PullRequestDeployments { .. }
        | Command::PullRequestTimeline { .. }
        | Command::PullRequestViewedFiles { .. }
        | Command::PullRequestDiff { .. }
        | Command::PullRequestDiffFileContents { .. }
        | Command::PullRequestLinkedThreads { .. }
        | Command::ThreadPullRequest { .. }
        | Command::SubscribePullRequestRefreshes { .. }
        | Command::SubscribePullRequest { .. }
        | Command::SubscribeVcsStatus { .. }
        | Command::SubscribeVcsBranch { .. }
        | Command::VcsRefreshUpstream { .. }
        | Command::SearchThreads { .. }
        | Command::SubscribeTerminal { .. }
        | Command::TerminalInput { .. }
        | Command::TerminalResize { .. }
        | Command::WorkspaceListEntries { .. }
        | Command::WorkspaceReadFile { .. }
        | Command::WorkspaceAssetUrl { .. }
        | Command::WorkspaceGitStatus { .. }
        | Command::WorkspaceSearchEntries { .. }
        | Command::WorkspaceSearchContents { .. }
        | Command::SubscribeWorkspace { .. }
        | Command::Pong { .. }
        | Command::MergeBack { .. }
        | Command::HandoffTakeOver { .. }
        | Command::DesktopScreenAttach { .. }
        | Command::ScreenTabReply { .. }
        | Command::PermissionGuideReply { .. }
        | Command::ScreenTabEvent { .. }
        | Command::ScreenTabFavicon { .. } => 10,
        Command::MemoryListFiles { .. }
        | Command::MemoryReadFile { .. }
        | Command::MemoryWriteFile { .. }
        | Command::MemorySearch { .. }
        | Command::MemoryForget { .. }
        | Command::MemorySyncNow { .. }
        | Command::MemoryCompact { .. }
        | Command::MemoryRebuildIndex { .. }
        | Command::MemoryExternalSources { .. }
        | Command::MemoryExternalSourceAdd { .. }
        | Command::MemoryExternalSourceRefresh { .. }
        | Command::MemoryExternalSourceRemove { .. }
        | Command::MemoryDreamNow { .. }
        | Command::MemoryCancelDream { .. }
        | Command::MemoryDreamPending { .. }
        | Command::MemoryDreamResolve { .. }
        | Command::MemoryTurnReceipt { .. }
        | Command::MemoryApprovePendingL1 { .. }
        | Command::MemoryRejectPendingL1 { .. }
        | Command::MemoryListHistoryRuns { .. }
        | Command::MemoryRevertRun { .. }
        | Command::MemoryRemoveFile { .. }
        | Command::MemorySemanticAction { .. }
        | Command::MemoryEffectivePrompt { .. } => 11,
        Command::ListScheduledTasks { .. }
        | Command::CreateScheduledTask { .. }
        | Command::UpdateScheduledTask { .. }
        | Command::DeleteScheduledTask { .. }
        | Command::RunScheduledTask { .. } => 12,
        Command::SshHostPrepare { .. }
        | Command::SshHostsList { .. }
        | Command::SshConnect { .. }
        | Command::SshForget { .. }
        | Command::CodeJoinStart { .. }
        | Command::CodeJoinFinish { .. }
        | Command::CodeJoinAnswer { .. }
        | Command::AccountJoinAnswer { .. }
        | Command::MachineInviteCreate { .. }
        | Command::MachineJoinInvite { .. }
        | Command::LanLease { .. }
        | Command::TailnetPeersList { .. }
        | Command::IdentityRead { .. }
        | Command::IdentitySet { .. }
        | Command::PoolPrimarySet { .. }
        | Command::FleetUpdateCheck { .. }
        | Command::FleetUpdateApply { .. }
        | Command::OpencodexSync { .. }
        | Command::ImportFromDev { .. }
        | Command::DismissDevImportOffer { .. } => 13,
        Command::LinkThreadPullRequest { .. }
        | Command::UnlinkThreadPullRequest { .. }
        | Command::WatchThreadPullRequest { .. }
        | Command::SetClientPresence { .. } => 16,
    }
}

/// One part of [execute], built in its own frame and boxed.
#[inline(never)]
fn execute_boxed<'a>(
    part: u8,
    host: &'a Host,
    frame: Command,
    arrived: tokio::time::Instant,
    conn_id: u64,
    conn_alive: Option<&'a Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Executed> + Send + 'a>> {
    match part {
        0 => Box::pin(execute_0(host, frame, arrived)),
        1 => Box::pin(execute_1(host, frame, arrived, conn_id, conn_alive)),
        2 => Box::pin(execute_2(host, frame, arrived)),
        3 => Box::pin(execute_3(host, frame, arrived)),
        4 => Box::pin(execute_4(
            host,
            frame,
            arrived,
            conn_id != 0 && conn_alive.is_some() && !restrict_workspace,
        )),
        5 => Box::pin(execute_5(host, frame, arrived)),
        6 => Box::pin(execute_6(host, frame, arrived)),
        7 => Box::pin(execute_7(host, frame, arrived)),
        8 => Box::pin(execute_8(host, frame, arrived, restrict_workspace)),
        9 => Box::pin(execute_9(host, frame, arrived)),
        11 => Box::pin(execute_11(host, frame)),
        12 => Box::pin(execute_12(host, frame)),
        13 => Box::pin(execute_13(host, frame)),
        14 => Box::pin(execute_14(host, frame)),
        15 => Box::pin(async move {
            crate::forge::ws::pr_writes::execute_write(host, host.inner.forge.host(), frame)
                .await
                .map_err(Into::into)
        }),
        16 => Box::pin(execute_16(host, frame)),
        _ => Box::pin(execute_10(host, frame, arrived)),
    }
}

impl Host {
    fn project_card_mode(&self, card: ThreadCard) -> ThreadCard {
        let mut card = self.with_fence(card);
        if card.machine.is_none() {
            card.interaction_mode = Some(if self.supplied_card_in_plan_mode(&card) {
                goat2_contracts::ProviderInteractionMode::Plan
            } else {
                goat2_contracts::ProviderInteractionMode::Default
            });
        }
        card
    }
}

#[async_trait]
impl WsHost for Host {
    fn relay_telemetry(&self) -> Option<goat2_fleet::RelayTrafficCounters> {
        self.inner
            .mesh
            .with_pen_links(|links| links.map(|links| links.aggregate_relay_counters()))
    }
    fn storage_measure_dir(&self) -> Option<std::path::PathBuf> {
        Some(self.inner.opts.data_dir.clone())
    }
    fn asset_service(&self) -> Option<Arc<crate::assets::AssetService>> {
        Some(self.inner.files.assets().clone())
    }
    async fn thread_media_context(&self, id: &ThreadId) -> Option<crate::api::MediaCallerContext> {
        let card = self.inner.store.card(id)?;
        let ws = crate::worktree::wiring::resolve_thread_cwd(&card)
            .await
            .ok();
        Some(crate::api::MediaCallerContext {
            workspace_root: ws.map(std::path::PathBuf::from),
            is_plan_mode: self.supplied_card_in_plan_mode(&card),
            runtime_mode: card.engine.runtime_mode,
        })
    }
    fn auto_update_state(&self) -> Option<goat2_contracts::FleetAutoUpdateState> {
        self.inner
            .auto_update
            .get()
            .and_then(|runner| runner.state())
    }
    fn reconcile_remote_card_holds(&self, links: &Arc<crate::pen_links::PenLinks>) {
        self.inner
            .mesh
            .remote_dispatch()
            .reconcile_card_holds(links);
    }
    async fn remote_list_refs(
        &self,
        machine: &goat2_contracts::MachineRef,
        request: crate::vcs_refs::ListRefsRequest,
    ) -> Result<goat2_contracts::VcsListRefsResult, CommandError> {
        crate::mcp::remote_dispatch::ui_list_refs(self, machine, request).await
    }
    async fn remote_mcp_status(&self) -> Result<Value, crate::api::RemoteMcpHttpError> {
        self.inner.mcp.remote_mcp().status().await
    }
    fn mcp_oauth_api(&self) -> Option<Arc<dyn goat2_host_ports::mcp_oauth::McpOAuthApi>> {
        Some(self.inner.mcp.oauth()?.clone())
    }
    fn channel_oauth_callback_api(
        &self,
    ) -> Option<Arc<dyn goat2_host_ports::api::ChannelOAuthCallbackApi>> {
        Some(Arc::new(self.clone()))
    }
    async fn remote_mcp_update_settings(
        &self,
        body: Value,
    ) -> Result<Value, crate::api::RemoteMcpHttpError> {
        let tools = self.mcp_tools_http()?;
        self.inner
            .mcp
            .remote_mcp()
            .update_settings(tools, body)
            .await
    }
    async fn remote_mcp_create_grant(
        &self,
        body: Value,
    ) -> Result<Value, crate::api::RemoteMcpHttpError> {
        self.inner.mcp.remote_mcp().create_grant(body).await
    }
    async fn remote_mcp_revoke_grant(
        &self,
        grant_id: &str,
    ) -> Result<Value, crate::api::RemoteMcpHttpError> {
        self.inner.mcp.remote_mcp().revoke_grant(grant_id).await
    }
    async fn remote_mcp_revoke_all(&self) -> Result<Value, crate::api::RemoteMcpHttpError> {
        self.inner.mcp.remote_mcp().revoke_all().await
    }
    fn ui_token(&self) -> String {
        self.inner.opts.ui_token.clone()
    }
    fn serves_computer_use_permissions(&self) -> bool {
        crate::cua::status::serves()
    }
    fn serves_computer_use_apps(&self) -> bool {
        self.cua_desk().is_some()
    }
    fn serves_desktop_apps(&self) -> bool {
        Host::serves_desktop_apps(self)
    }
    fn soft_delete_receipts(&self) -> Option<bool> {
        Some(Host::soft_delete_receipts_enabled(self))
    }
    fn bot_model_policy(&self) -> bool {
        crate::bot::model_policy::enabled(self)
    }
    fn overlaid_threads(&self) -> Vec<ThreadId> {
        self.overlaid_threads()
    }
    fn read_refreshed_since(&self, card_seq: u64) -> Vec<ThreadId> {
        Host::read_refreshed_since(self, card_seq)
    }
    fn search_index(&self) -> Option<Arc<crate::search::SearchIndex>> {
        Host::search_index(self).cloned()
    }
    fn forge(&self) -> Option<Arc<crate::forge::host::ForgeHost>> {
        Some(self.inner.forge.host().clone())
    }
    fn serves_forge(&self) -> bool {
        self.inner.forge.host().serves_forge()
    }
    fn serves_secrets(&self) -> bool {
        Host::serves_secrets(self)
    }
    fn serves_slack_channel(&self) -> bool {
        crate::channels::slack_runtime::runtime(self).is_some_and(|rt| rt.serves())
    }
    fn serves_bot_channels(&self) -> bool {
        self.bot_channels_enabled()
    }
    fn serves_remote_thread_context(&self) -> bool {
        true
    }
    fn serves_bot_stall_alerts(&self) -> bool {
        self.options().bot_watchdog
    }
    fn serves_bot_stall_stop(&self) -> bool {
        self.options().bot_watchdog
    }
    fn serves_bot_work_ledger(&self) -> bool {
        crate::bot::watchdog::serves_rows(self)
    }
    fn bot_work_rows(&self, bot_id: &goat2_contracts::BotId) -> Vec<goat2_contracts::BotWorkRow> {
        if !crate::bot::watchdog::serves_rows(self) {
            return Vec::new();
        }
        crate::bot::watchdog::work_rows(self, bot_id)
    }
    fn serves_ssh_connect(&self) -> bool {
        true
    }
    fn serves_bot_proposals(&self) -> bool {
        self.options().bot_proposals_enabled
    }
    fn serves_bot_tools(&self) -> bool {
        self.inner.opts.bot_tools_enabled
    }
    fn serves_machine_identity(&self) -> bool {
        true
    }
    fn serves_tailnet_peers(&self) -> bool {
        true
    }
    fn serves_code_join(&self) -> bool {
        true
    }
    fn serves_machine_invite(&self) -> bool {
        true
    }
    fn code_joins(&self) -> Vec<goat2_contracts::CodeJoinRequest> {
        let sched = self.inner.sched.clone();
        self.code_join_state()
            .waiting(&self.inner.opts.data_dir, Arc::new(move || sched.touch()))
    }
    fn account_join_approvals(&self) -> Vec<goat2_contracts::AccountJoinApprovalRequest> {
        let sched = self.inner.sched.clone();
        self.code_join_state()
            .account_joins()
            .waiting(&self.inner.opts.data_dir, Arc::new(move || sched.touch()))
    }
    fn memory(&self) -> Option<Arc<crate::memory::MemoryService>> {
        Some(self.inner.secrets.memory().clone())
    }
    fn watch_memory_status(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::MemoryStatusSnapshot>> {
        Some(self.inner.secrets.memory().watch_status())
    }
    fn peer_device_id(&self, pen_node_id: &str) -> Option<String> {
        let links = self.inner.mesh.pen_links()?;
        links
            .bound_members()
            .into_iter()
            .find(|(nid, _, _)| nid == pen_node_id)
            .map(|(_, dev, _)| dev)
    }
    fn peer_dialer(&self) -> Option<Arc<dyn crate::mcp::remote_dispatch::PeerDialer>> {
        self.inner.mesh.remote_dispatch().current_dialer()
    }
    async fn remote_panel_rpc(
        &self,
        machine: &goat2_contracts::MachineRef,
        frame: goat2_contracts::ClientFrame,
    ) -> Result<(serde_json::Value, goat2_contracts::MachineRef), CommandError> {
        Box::pin(crate::mcp::remote_dispatch::ui_thread_panel(
            self, machine, frame,
        ))
        .await
    }
    async fn remote_settings_rpc(
        &self,
        machine: &goat2_contracts::MachineRef,
        frame: goat2_contracts::ClientFrame,
    ) -> Result<(serde_json::Value, goat2_contracts::MachineRef), CommandError> {
        Box::pin(crate::mcp::remote_dispatch::ui_remote_settings(
            self, machine, frame,
        ))
        .await
    }
    async fn remote_projects_rpc(
        &self,
        machine: &goat2_contracts::MachineRef,
        frame: goat2_contracts::ClientFrame,
    ) -> Result<serde_json::Value, CommandError> {
        Box::pin(crate::mcp::remote_dispatch::ui_remote_projects(
            self, machine, frame,
        ))
        .await
    }
    async fn remote_asset_url(
        &self,
        machine: &goat2_contracts::MachineRef,
        frame: goat2_contracts::ClientFrame,
    ) -> CommandReply {
        if crate::mcp::remote_dispatch::resolve_target_machine(self, machine).is_none() {
            return Err(command_error(
                Reason::InvalidRequest,
                "this machine's own files are not opened through another machine",
            ));
        }
        Box::pin(crate::mcp::remote_dispatch::ui_asset_url(
            self, machine, frame,
        ))
        .await
    }
    fn files_internal_dir(&self) -> Option<std::path::PathBuf> {
        Some(self.inner.opts.data_dir.clone())
    }
    /// Lane P3-F reads (`workspace_read_file`, `workspace_asset_url`): the key is reserved with a
    /// keyed digest of the arguments, as `handoff_take_over` reserves its key, and an identical
    /// repeat runs again; nothing of the answer is cached. Admitted under the command lock (and the
    /// refresh admission lock), as every command is: a command holding the lock has either cached
    /// its key or registered it in flight before a read can look, so the two never both run on one
    /// key (lane C review on be147f7).
    #[allow(clippy::result_large_err)] // reason: large error type kept as is
    async fn reserve_read(
        &self,
        client_request_id: &str,
        args: Value,
    ) -> Result<(), crate::api::CommandError> {
        if client_request_id.is_empty() {
            return Err(command_error(
                Reason::InvalidRequest,
                "clientRequestId is empty",
            ));
        }
        let args = digest_of(&args);
        let _admission = self.inner.command_lock.lock("reserve_read").await;
        let _refresh = REFRESH_ADMISSION.lock().unwrap_or_else(|e| e.into_inner());
        let conflict = || {
            Err(command_error(
                Reason::IdempotencyConflict,
                "clientRequestId was already used with different arguments",
            ))
        };
        if self
            .inner
            .in_flight
            .lock()
            .expect("in flight")
            .get(client_request_id)
            .is_some_and(|running| running.args != args)
        {
            return conflict();
        }
        let mut dedupe = self.inner.dedupe.lock().expect("dedupe");
        match dedupe.get(client_request_id) {
            Some(entry) if entry.rerun && entry.args.as_ref() == Some(&args) => Ok(()),
            Some(_) => conflict(),
            None => {
                dedupe.insert_read(
                    client_request_id.to_owned(),
                    DedupeEntry {
                        args: Some(args),
                        rebuilt: None,
                        reply: Ok(CommandValue::default()),
                        rerun: true,
                    },
                );
                Ok(())
            }
        }
    }

    fn store(&self) -> Arc<dyn ThreadStore> {
        self.inner.store.clone()
    }

    fn bots(&self) -> Vec<BotProfile> {
        self.inner.bot.lock_bots().expect("bots").clone()
    }

    fn serve_card(&self, card: ThreadCard) -> ThreadCard {
        let card = self.project_card_mode(card);
        crate::bot::attention::serve(self, card)
    }

    fn serve_snapshot_card(&self, card: ThreadCard) -> (ThreadCard, bool) {
        let card = self.project_card_mode(card);
        crate::bot::attention::serve_snapshot(self, card)
    }

    fn refresh_snapshot_cards(&self, threads: Vec<ThreadId>) {
        crate::bot::attention::refresh_snapshots(self, threads);
    }

    fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
        self.inner.cards_tx.subscribe()
    }

    fn watch_thread(
        &self,
        thread_id: &ThreadId,
    ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
        self.watch(thread_id)
    }
    fn open_thread_view(&self, thread_id: &ThreadId) -> Option<Box<dyn Send + Sync>> {
        Some(Box::new(
            self.inner
                .mesh
                .remote_dispatch()
                .view_thread(self, thread_id),
        ))
    }
    fn open_remote_thread_view(&self) -> Option<Box<dyn crate::api::RemoteThreadView>> {
        Some(Box::new(
            self.inner.mesh.remote_dispatch().open_remote_view(self),
        ))
    }
    fn thread_child_machines(
        &self,
        thread_id: &ThreadId,
        devices: &[String],
    ) -> Vec<serde_json::Value> {
        self.inner
            .mesh
            .remote_dispatch()
            .thread_child_machines(self, thread_id, devices)
    }
    fn mesh_bound_devices(&self) -> Vec<String> {
        self.inner
            .mesh
            .with_pen_links(|links| links.map(|links| links.bound_devices(64)))
            .unwrap_or_default()
    }

    fn live_streams(
        &self,
        thread_id: &ThreadId,
        streams: &[u64],
    ) -> std::collections::HashSet<u64> {
        Host::live_streams(self, thread_id, streams)
    }

    fn running_items(&self, thread_id: &ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>> {
        let order = self.publish_order(thread_id);
        let _ordered = order.lock().expect("publish order");
        self.inner
            .live
            .lock()
            .expect("live")
            .get(thread_id)
            .map(|live| live.running_items.values().cloned().collect())
            .unwrap_or_default()
    }

    fn item_is_running(&self, thread_id: &ThreadId, item: &Arc<goat2_contracts::TurnItem>) -> bool {
        // No publish-order lock: appends hold it across the store write, and this runs per live
        // frame per subscriber. A completion appended but not yet published can let one start
        // through; its item.completed line follows in the same queue and the web drops the row.
        self.inner
            .live
            .lock()
            .expect("live")
            .get(thread_id)
            .and_then(|live| live.running_items.get(&item.id))
            .is_some_and(|current| Arc::ptr_eq(current, item))
    }

    async fn command(&self, command: Command) -> CommandReply {
        handle(self, command).await
    }

    async fn command_from_connection(
        &self,
        conn_id: u64,
        conn_alive: Arc<std::sync::atomic::AtomicBool>,
        command: Command,
    ) -> CommandReply {
        let trace = crate::send_trace::current();
        let result = handle_for_connection(self, conn_id, Some(conn_alive), command, false).await;
        if let Some(trace) = trace {
            if result.is_err() {
                trace.mark("command_rejected");
            }
            trace.finish(self.inner.diagnostics.as_ref());
        }
        result
    }

    async fn command_from_phone_connection(
        &self,
        conn_id: u64,
        conn_alive: Arc<std::sync::atomic::AtomicBool>,
        command: Command,
    ) -> CommandReply {
        let trace = crate::send_trace::current();
        let authorization = if is_remote_control(self, &command) {
            Ok(())
        } else {
            authorize_phone_workspace_change(self, &command).await
        };
        let result = match authorization {
            Ok(()) => handle_for_connection(self, conn_id, Some(conn_alive), command, true).await,
            Err(error) => Err(error),
        };
        if let Some(trace) = trace {
            if result.is_err() {
                trace.mark("command_rejected");
            }
            trace.finish(self.inner.diagnostics.as_ref());
        }
        result
    }

    fn disconnect_ui(&self, conn_id: u64) {
        self.artifact_render_disconnect(conn_id);
        if self.inner.bot.presence().disconnect(conn_id)
            && let Some(doorbell) = self.inner.doorbell.get()
        {
            doorbell.flush_held_on_away();
        }
        if let Some(links) = self.inner.mesh.pen_links_expect() {
            links.disconnect_ui(conn_id);
        }
    }

    fn update_presence(
        &self,
        conn_id: u64,
        is_phone: bool,
        update: goat2_host_kit::presence_registry::PresenceUpdate,
    ) {
        if self.inner.bot.presence().update(conn_id, is_phone, update)
            && let Some(doorbell) = self.inner.doorbell.get()
        {
            doorbell.flush_held_on_away();
        }
    }

    fn notification_dismissals(&self) -> Option<crate::api::DismissReceiver> {
        Some(self.inner.bot.presence().dismissals().subscribe())
    }

    fn watch_providers(&self) -> tokio::sync::watch::Receiver<crate::providers::ProviderList> {
        self.providers_subscribe()
    }

    fn provider_handoff(&self) -> bool {
        self.inner.opts.provider_handoff
    }

    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        match self.inner.forge.projects() {
            Ok(projects) => Ok(projects.subscribe()),
            Err(reason) => Err(reason.clone()),
        }
    }

    fn watch_project_clones(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>>> {
        Some(Host::watch_project_clones(self))
    }
    fn start_project_clone(
        &self,
        req: crate::projects::StartProjectCloneRequest,
    ) -> Result<goat2_contracts::ProjectCloneStarted, Box<goat2_contracts::CommandError>> {
        Host::start_project_clone(self, req)
    }
    async fn cancel_project_clone(
        &self,
        id: &str,
    ) -> Option<goat2_contracts::ProjectCloneActionResult> {
        Some(Host::cancel_project_clone(self, id).await)
    }

    fn watch_settings(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::HostSettings>> {
        Some(self.inner.settings.watch())
    }

    fn live_access(&self) -> Option<goat2_host_kit::live_access::LiveAccessFence> {
        Some(self.inner.settings.live_access())
    }

    fn watch_appearance(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::ClientAppearanceSettings>> {
        Some(self.inner.appearance.watch_client())
    }

    fn update_appearance(
        &self,
        patch: goat2_contracts::ClientAppearancePatch,
    ) -> Result<goat2_contracts::ClientAppearanceSettings, Box<crate::api::CommandError>> {
        use crate::appearance::AppearanceUpdateError;
        self.inner
            .appearance
            .update_person_appearance(patch)
            .map_err(|error| match error {
                AppearanceUpdateError::Invalid(why) => Box::new(crate::api::command_error(
                    crate::api::Reason::InvalidParams,
                    why,
                )),
                AppearanceUpdateError::NotSaved(why) => Box::new(crate::api::command_error(
                    crate::api::Reason::NotAvailable,
                    why,
                )),
            })
    }

    fn watch_computer_use_state(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::ComputerUseControlState>> {
        Some(self.inner.screen.computer_use_state().subscribe())
    }

    fn read_client_preferences(
        &self,
    ) -> Result<goat2_contracts::ClientPreferences, Box<crate::api::CommandError>> {
        self.inner.appearance.read_preferences().map_err(|e| {
            Box::new(crate::api::command_error(
                crate::api::Reason::NotAvailable,
                e,
            ))
        })
    }
    fn update_client_preferences(
        &self,
        patch: goat2_contracts::ClientPreferencesPatch,
    ) -> Result<goat2_contracts::ClientPreferences, Box<crate::api::CommandError>> {
        if patch
            .onboarding_started_at
            .as_deref()
            .is_some_and(|value| chrono::DateTime::parse_from_rfc3339(value).is_err())
            || patch
                .onboarding_completed_at
                .as_deref()
                .is_some_and(|value| chrono::DateTime::parse_from_rfc3339(value).is_err())
            || patch
                .default_model_selection
                .as_ref()
                .and_then(|value| value.as_ref())
                .is_some_and(|value| {
                    !goat2_contracts::project_ops::valid_client_model_selection(value)
                })
        {
            return Err(Box::new(crate::api::command_error(
                crate::api::Reason::InvalidParams,
                "invalid client preferences",
            )));
        }
        self.inner
            .appearance
            .update_preferences(patch)
            .map_err(|e| {
                Box::new(crate::api::command_error(
                    crate::api::Reason::NotAvailable,
                    e,
                ))
            })
    }
    async fn wait_operational(&self) -> Result<(), String> {
        self.inner.sched.startup.wait_operational().await
    }
    fn main_bot_model_chosen_by_person(&self) -> Option<bool> {
        let bot = self
            .inner
            .bot
            .lock_bots()
            .ok()?
            .iter()
            .find(|bot| bot.role == goat2_contracts::BotRole::Main)?
            .clone();
        Some(!crate::bot::registry::default_model_chosen_by_host(
            self, &bot,
        ))
    }

    fn watch_keybindings(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<Vec<goat2_contracts::KeybindingEntry>>> {
        Some(self.inner.appearance.watch_keybindings())
    }

    fn keybindings_config_path(&self) -> Option<String> {
        Some(
            self.inner
                .appearance
                .keybindings_path()
                .to_string_lossy()
                .into_owned(),
        )
    }

    fn save_keybindings(
        &self,
        rules: Vec<goat2_contracts::KeybindingEntry>,
        if_absent: bool,
    ) -> Result<Vec<goat2_contracts::KeybindingEntry>, Box<crate::api::CommandError>> {
        use crate::appearance::KeybindingsSaveError;
        self.inner
            .appearance
            .save_keybindings(rules, if_absent)
            .map_err(|error| match error {
                KeybindingsSaveError::Invalid(why) => Box::new(crate::api::command_error(
                    crate::api::Reason::InvalidParams,
                    why,
                )),
                KeybindingsSaveError::NotSaved(why) => Box::new(crate::api::command_error(
                    crate::api::Reason::NotAvailable,
                    why,
                )),
            })
    }

    fn preview_frames(&self) -> Option<Arc<crate::cua::live_frames::LiveFramesHub>> {
        self.inner.opts.preview_frames.clone()
    }

    fn browser_preview_frames(
        &self,
    ) -> Option<Arc<crate::screen::live_frames::BrowserLiveFramesHub>> {
        Some(self.inner.screen.browser_preview_frames().clone())
    }

    fn watch_inbox(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<crate::core::inbox_feed::InboxState>> {
        self.inner.bot.inbox_feed().watch()
    }

    fn watch_attention(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        Some(crate::bot::alerts::watch(self))
    }

    fn attention_after(
        &self,
        sequence: u64,
    ) -> Result<crate::api::AttentionPage, crate::bot::alerts::AlertsError> {
        // P2-E's store decides the page and its gap in one step under its lock, from its
        // recorded lost ranges (C5-22, C5-29).
        let page = crate::bot::alerts::page_after(self, sequence)?;
        Ok(crate::api::AttentionPage {
            gap: page
                .gap
                .map(|(from, to)| goat2_contracts::AttentionGap { from, to }),
            events: page.events,
        })
    }

    fn host_status(&self) -> Option<crate::api::HostStatusValue> {
        let (pressure, disk) = self.pressure().to_contract();
        let admission = self.admission();
        Some(crate::api::HostStatusValue {
            pressure,
            disk,
            admission: goat2_contracts::HostAdmission {
                running: u32::try_from(admission.running).unwrap_or(u32::MAX),
                waiting: u32::try_from(admission.waiting).unwrap_or(u32::MAX),
                // The contract lists at most 1000; waiting stays the true count.
                waiting_thread_ids: admission.held_by_pressure.into_iter().take(1000).collect(),
                max_runs: admission
                    .max_runs
                    .map(|m| u32::try_from(m).unwrap_or(u32::MAX)),
            },
            screen_relay_ready: self.inner.screen.screen_relay().serves()
                && self.inner.screen.screen_relay().is_attached(),
            provider_routes: self.inner.providers.routes(),
            git_text_generation: crate::git_text::ready(self),
            folders_not_responding: crate::core::folders_not_responding(),
            pool_main: crate::bot::pool_view::for_clients(self),
            pool_brain: crate::bot::pool_view::brain_for_clients(self),
        })
    }

    fn dev_import_status(&self) -> Option<goat2_contracts::DevImportStatus> {
        Host::dev_import_status(self)
    }

    fn watch_host_status(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        Some(self.watch_admission())
    }

    fn has_fleet_observers(&self) -> bool {
        self.inner
            .mesh
            .fleet_observers()
            .load(std::sync::atomic::Ordering::Relaxed)
            > 0
    }

    fn register_fleet_observer(&self) -> Option<Box<dyn std::any::Any + Send + Sync>> {
        struct FleetObserverGuard {
            count: Arc<std::sync::atomic::AtomicUsize>,
            pen_links: Arc<std::sync::Mutex<Option<Arc<crate::pen_links::PenLinks>>>>,
            _pen_guard: Option<crate::pen_links::PenObserverGuard>,
        }
        impl Drop for FleetObserverGuard {
            fn drop(&mut self) {
                self.count
                    .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
                self._pen_guard.take();
                if let Some(links) = self
                    .pen_links
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone()
                {
                    links.notify_observer_change();
                }
            }
        }
        self.inner
            .mesh
            .fleet_observers()
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let pen_guard = self
            .inner
            .mesh
            .with_pen_links(|links| links.map(|links| links.acquire_observer()));
        Some(Box::new(FleetObserverGuard {
            count: Arc::clone(self.inner.mesh.fleet_observers()),
            pen_links: Arc::clone(self.inner.mesh.pen_links_slot()),
            _pen_guard: pen_guard,
        }))
    }

    fn watch_storage_cleanup(
        &self,
    ) -> Option<
        tokio::sync::watch::Receiver<
            Option<Arc<goat2_contracts::storage_cleanup::StorageCleanupReport>>,
        >,
    > {
        Some(Host::watch_storage_cleanup(self))
    }

    fn watch_storage_cleanup_run(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<crate::worktree::storage::RunFeed>> {
        Some(self.inner.forge.storage_cleanup().watch_run())
    }

    fn watch_artifacts(
        &self,
    ) -> Option<tokio::sync::broadcast::Receiver<crate::api::ArtifactUpdate>> {
        self.artifact_store()
            .map(|_| self.inner.files.artifact_updates().subscribe())
    }

    fn this_machine(&self) -> Option<goat2_contracts::MachineRef> {
        self.inner.mesh.machine().get()?.as_ref().ok().cloned()
    }

    fn live_heads_poke(&self) -> Option<goat2_mesh::live_heads::LiveHeadPoke> {
        Host::live_heads_poke(self)
    }

    fn live_heads_digest(&self) -> Option<goat2_mesh::live_heads::LiveHeadDigest> {
        Host::live_heads_digest(self)
    }

    async fn handle_peer_rpc(
        &self,
        peer: &crate::ws::peer::Peer,
        request: crate::mcp::remote_dispatch::PeerRpcRequest,
    ) -> crate::mcp::remote_dispatch::PeerRpcResponse {
        crate::mcp::remote_dispatch::handle_peer_rpc(self, peer, request).await
    }

    async fn handle_peer_rpc_with_access(
        &self,
        peer: &crate::ws::peer::Peer,
        request: crate::mcp::remote_dispatch::PeerRpcRequest,
        access: &Arc<crate::ws::peer::PeerAccess>,
    ) -> crate::mcp::remote_dispatch::PeerRpcResponse {
        crate::mcp::remote_dispatch::handle_peer_rpc_with_access(self, peer, request, Some(access))
            .await
    }

    fn remote_cards(&self) -> Option<Arc<goat2_mesh::remote::RemoteCards>> {
        self.inner
            .mesh
            .remote_links()
            .get()
            .map(|links| links.hub())
    }

    fn overflow_trigger(&self) -> Option<Arc<crate::ws::OverflowTrigger>> {
        self.inner.mesh.overflow_trigger().get().cloned()
    }

    fn phones(&self) -> Option<Arc<crate::phones::Phones>> {
        self.inner.mesh.phones().get().cloned()
    }

    fn screen_relay(&self) -> Option<Arc<crate::screen::relay::TabRelay>> {
        Some(self.inner.screen.screen_relay().clone())
    }
    fn desktop_screen_supervisor(&self) -> Option<Arc<crate::screen::supervisor::Supervisor>> {
        Some(self.inner.screen.supervisor().clone())
    }

    fn fleet(&self) -> Option<Result<goat2_contracts::FleetSnapshot, String>> {
        let machine = match self.inner.mesh.machine().get()? {
            Ok(machine) => machine.clone(),
            Err(reason) => return Some(Err(reason.clone())),
        };
        let status = crate::api::WsHost::host_status(self)?;
        let folders_not_responding = status.folders_not_responding;
        let reading = self.latest_fleet_reading();
        let active_work = *self.watch_active_runs().borrow();
        let sample = reading
            .and_then(|reading| {
                goat2_fleet::host_sample(
                    &reading,
                    status.pressure,
                    status.disk,
                    status.admission,
                    active_work,
                )
            })
            .map(|mut sample| {
                sample.folders_not_responding = folders_not_responding;
                sample
            });
        let mut snapshot = goat2_fleet::this_device(
            machine.clone(),
            &goat2_host_kit::build_info::version(),
            sample,
            self.fleet_work(),
        );
        // Remote mesh machines bound and tracked over Pen 2 (Bridge #1).
        if let Some(links) = self.inner.mesh.pen_links_expect() {
            snapshot.relay = links.fleet_relay_usage();
            for remote in links.fleet_machines() {
                if remote.status.machine.node_id != machine.node_id {
                    snapshot.machines.push(remote);
                }
            }
        }
        // alerts only the host knows: refused mesh hellos (R-D S16), sorted by key
        snapshot.alerts = self.inner.mesh.identity_alerts().list();
        // the control record's leader, Home, voters and quorum (P4-15), while it runs
        if let Some(cp) = self.inner.mesh.control_plane().get() {
            (snapshot.control_plane, snapshot.home) = cp.fleet_metadata();
        }
        Some(Ok(snapshot))
    }

    fn fleet_usage(&self) -> Option<Result<Vec<goat2_contracts::FleetMachineUsage>, String>> {
        let machine = match self.inner.mesh.machine().get()? {
            Ok(machine) => machine.clone(),
            Err(reason) => return Some(Err(reason.clone())),
        };
        // This machine from its own providers list (account keys filled by the providers
        // module), the others from their last mesh status (no new connection).
        let local = self
            .inner
            .providers
            .current()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|entry| {
                Some(goat2_contracts::FleetProviderUsage {
                    instance_id: entry.instance_id.as_str().to_owned(),
                    driver: entry.driver,
                    display_name: entry.display_name,
                    usage: entry.usage?,
                })
            });
        let mut machines: Vec<_> = goat2_fleet::usage::machine_usage(
            machine.clone(),
            goat2_contracts::MachineState::Online,
            None,
            local,
        )
        .into_iter()
        .collect();
        if let Some(links) = self.inner.mesh.pen_links_expect() {
            machines.extend(
                links
                    .fleet_usage_machines()
                    .into_iter()
                    .filter(|remote| remote.machine.node_id != machine.node_id),
            );
        }
        machines.sort_by(|a, b| a.machine.node_id.cmp(&b.machine.node_id));
        Some(Ok(machines))
    }

    fn serves_fleet_usage(&self) -> bool {
        true
    }

    fn lan_connections_status(&self) -> Option<goat2_contracts::LanConnectionsStatus> {
        // Shown once the host drives Pen's switch (the split-feature switch, with the web half).
        if !goat2_host_kit::lan_switch::HOST_DRIVES_SWITCH {
            return None;
        }
        let setting = self.inner.settings.get().direct_mode_setting();
        Some(
            self.inner
                .mesh
                .lan()
                .status(setting, std::time::Instant::now()),
        )
    }

    fn watch_lan_connections(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        goat2_host_kit::lan_switch::HOST_DRIVES_SWITCH.then(|| self.inner.mesh.lan().subscribe())
    }

    fn current_providers(&self) -> crate::providers::ProviderList {
        self.inner.providers.current()
    }

    fn stalled_ms_since(&self, since: std::time::Instant) -> u64 {
        self.inner.stall.stalled_ms_since(since)
    }

    fn terminals(&self) -> Option<Arc<crate::terminal::TerminalService>> {
        Some(self.inner.files.terminals().clone())
    }

    fn checkpoints(&self) -> Option<Arc<crate::checkpoint::CheckpointService>> {
        Some(self.inner.forge.checkpoints().clone())
    }

    fn watch_usage(&self) -> Option<crate::api::UsageWatch> {
        Some(self.inner.usage_ledger.subscribe())
    }

    fn usage_has_scanned(&self) -> Option<bool> {
        Some(self.inner.usage_ledger.has_snapshot())
    }

    async fn query_usage(&self, refresh: bool) -> Option<goat2_contracts::UsageLedgerSnapshot> {
        Some(self.inner.usage_ledger.query(refresh).await)
    }

    fn pen_links(&self) -> Option<Arc<crate::pen_links::PenLinks>> {
        self.inner.mesh.pen_links_expect()
    }

    async fn diagnostics_snapshot(
        &self,
        opts: crate::diagnostics::HostDiagnosticsOptions,
    ) -> Option<crate::diagnostics::HostDiagnosticsSnapshot> {
        let diag = self.inner.diagnostics.as_ref()?;
        let status = crate::api::WsHost::host_status(self);
        let (pressure, disk, admission, folders_not_responding) = match status {
            Some(s) => (
                Some(s.pressure),
                Some(s.disk),
                Some(s.admission),
                s.folders_not_responding,
            ),
            None => (None, None, None, Vec::new()),
        };
        let mut snapshot = diag
            .collect_snapshot(opts, pressure, disk, admission, Some(&self.inner.stall))
            .await;
        snapshot.folders_not_responding = folders_not_responding;
        snapshot.memory_withdrawals = Some(self.memory_withdrawals());
        snapshot.mcp_servers = Some(self.mcp_telemetry_snapshot().await);
        snapshot.forge_quota = crate::diagnostics::forge_quota_diagnostics(
            &self.inner.forge.host().forge_quota_with_spend().await,
        );
        Some(snapshot)
    }

    async fn build_problem_report(
        &self,
        request: crate::diagnostics::ProblemReportRequest,
    ) -> Option<crate::diagnostics::ProblemReportBundle> {
        let mut literals = crate::diagnostics::PrivateLiterals::default();
        literals
            .paths
            .push(self.options().data_dir.to_string_lossy().into_owned());
        for key in ["HOME", "USERPROFILE"] {
            if let Ok(val) = std::env::var(key) {
                literals.paths.push(val);
            }
        }
        for key in ["USER", "USERNAME", "HOSTNAME"] {
            if let Ok(val) = std::env::var(key) {
                literals.identifiers.push(val);
            }
        }
        let diagnostics_val = if request.include_diagnostics {
            let snap = crate::api::WsHost::diagnostics_snapshot(
                self,
                crate::diagnostics::HostDiagnosticsOptions {
                    include_logs: true,
                    log_limit: 80,
                    min_log_level: None,
                    log_category: None,
                    rescan_strays: false,
                    rescan_storage: false,
                },
            )
            .await;
            if let Some(ref s) = snap {
                for fq in &s.forge_quota {
                    if let Some(ref acct) = fq.account {
                        literals.identifiers.push(acct.clone());
                    }
                }
            }
            snap.and_then(|s| serde_json::to_value(s).ok())
        } else {
            None
        };
        let (thread_outline, transcript_turns) = if let Some(ref raw_tid) = request.thread_id
            && (request.include_thread_outline || request.include_redacted_transcript)
        {
            let tid = ThreadId::new(raw_tid.trim());
            literals.identifiers.push(tid.as_str().to_owned());
            if let Some(card) = self.store().card(&tid) {
                if let Some(ref ws) = card.workspace {
                    if !ws.root.is_empty() {
                        literals.paths.push(ws.root.clone());
                    }
                    if let Some(ref wt) = ws.worktree_path {
                        literals.paths.push(wt.clone());
                    }
                }
                let last = self.store().last_seq(&tid).unwrap_or(0);
                // Strictly ONE bounded tail page (never read_after(thread, 0)).
                let lines = self
                    .store()
                    .read_page(&tid, last.saturating_add(1), 200)
                    .map(|(l, _)| l)
                    .unwrap_or_default();
                let (outline, turns) =
                    crate::diagnostics::extract_thread_report_data(card.kind.as_str(), &lines);
                (
                    request.include_thread_outline.then_some(outline),
                    if request.include_redacted_transcript {
                        turns
                    } else {
                        Vec::new()
                    },
                )
            } else {
                (None, Vec::new())
            }
        } else {
            (None, Vec::new())
        };
        Some(crate::diagnostics::build_problem_report(
            crate::diagnostics::ProblemReportInput {
                request,
                diagnostics: diagnostics_val,
                thread_outline,
                transcript_turns,
                private_literals: literals,
            },
        ))
    }

    fn assets(&self) -> Option<Arc<crate::assets::AssetService>> {
        Some(self.inner.files.assets().clone())
    }

    fn uploads(&self) -> Option<Arc<crate::assets::uploads::AttachmentUploads>> {
        Some(self.inner.files.uploads().clone())
    }

    fn artifact_render(
        &self,
    ) -> Option<Arc<goat2_host_assets::artifact_render::ArtifactRenderService>> {
        self.inner.files.artifact_render().clone()
    }

    fn cards_caught_up(&self) {
        // The search backfill of an incomplete index waits for the first cards frame (owner
        // 2026-11-29); started once.
        if let Some(index) = self.search_index() {
            index.start_backfill(
                Arc::downgrade(self.store()),
                Arc::new(crate::search::LoadPressure),
            );
        }
    }
    fn watch_cursor(
        &self,
        thread_id: &ThreadId,
    ) -> (
        Vec<goat2_contracts::AgentCursorSnapshot>,
        tokio::sync::mpsc::UnboundedReceiver<goat2_contracts::AgentCursorSnapshot>,
    ) {
        self.inner.screen.cursor().subscribe(thread_id)
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn test_pause_memory(
    key: String,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Sender<()>,
) {
    let (entered, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release) = tokio::sync::oneshot::channel();
    MEMORY_TEST_PAUSE
        .lock()
        .unwrap()
        .insert(key, MergeTestPause { entered, release });
    (entered_rx, release_tx)
}
