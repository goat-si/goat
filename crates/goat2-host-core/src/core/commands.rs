//! UI commands (`ClientFrame` command variants) and the [WsHost] implementation.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::limits::BLOB_THRESHOLD_BYTES;
use goat2_contracts::{
    BotId, BotProfile, BotRole, ChatAttachment, ChildStarted, EngineConfig, FollowUpMode,
    InputSource, ItemId, LogEvent, ModelSelection, ParentRef, ProviderInstanceId, RequestId, RunId,
    RuntimeMode, ThreadCard, ThreadChanged, ThreadCreated, ThreadId, ThreadKind, ThreadStatus,
    TurnItemBody,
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

/// Arguments recovered from an `input.accepted` log line at startup so a retry matches the
/// original send (or initial `start_thread`) while mismatched arguments or another command fail
/// with `idempotency_conflict`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RebuiltInput {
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

/// A remembered command result. `args: None` = rebuilt from the log at startup (checked via
/// `rebuilt` when recovered from `input.accepted`).
#[derive(Debug, Clone)]
pub struct DedupeEntry {
    pub args: Option<Value>,
    pub(crate) rebuilt: Option<RebuiltInput>,
    pub reply: CommandReply,
    /// A state-free command (`handoff_take_over`) or a refusal of a passing condition
    /// ([passing_refusal]): the key is reserved with its arguments, so another command reusing it
    /// is a conflict, but an identical repeat runs again instead of replaying `reply`.
    pub rerun: bool,
}

impl DedupeEntry {
    pub(crate) fn matches(&self, frame: &Command, args: &Value) -> bool {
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
    fn reserve_start(&mut self, key: String, args: Value) -> bool {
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
pub(crate) struct Refused {
    error: CommandError,
    passing: bool,
    reconcile_fork: bool,
}

impl Refused {
    /// A fork exists, but its parent notification needs reconciliation on retry.
    pub(super) fn fork_reconcile(error: CommandError) -> Self {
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
    pub(crate) fn passing(reason: Reason, message: impl Into<String>) -> Self {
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
type Executed = Result<CommandValue, Refused>;

/// True when the reply is a refusal marked passing ([Refused::passing], [Refusal::passing]): a
/// refusal of a condition that can pass, given before the command wrote or sent anything. The
/// dedupe then only reserves the clientRequestId with its arguments, and a repeat (the UI's
/// Resend) runs again instead of getting the refusal back (P3-T). It reads the mark only: an
/// unmarked refusal is replayed, whatever its reason or message.
///
/// The marked sites:
/// - the terminal UI hold, `not_allowed` while it holds the thread or `not_available` when the
///   terminal core cannot tell (actor `check_tui_free`: send_input, resume_queue,
///   terminal_open_tui);
/// - terminal_open_tui: `not_allowed` while work runs and its `not_available` refusals before it
///   stops the engine session (no terminal UI for the engine, no usable native id, working
///   directory or provider instance unavailable, launch not prepared). Preparing the launch may
///   lay out the instance's home first: repeating that is harmless;
/// - `not_available` for a workspace strategy and for commands whose host module has not landed
///   (the ACP registry included when this host has none);
/// - start_thread's `child_budget`, before the child is created;
/// - refresh_providers' "provider settings are being saved", before it probes;
/// - a provider sign-in command (auth start, cancel, respond, logout) the driver does not support.
///   auth_logout starts a provider re-probe before it returns that refusal: repeating it is
///   harmless;
/// - the ACP registry's `registry_unavailable` from its index refresh (search, prepare before it
///   installs).
///
/// start_thread with text unmarks a refusal of its first send_input: the thread exists by then.
fn passing_refusal(executed: &Executed) -> bool {
    matches!(executed, Err(refused) if refused.passing)
}

#[inline(never)]
fn box_record_command_receipt<'a>(
    host: &'a Host,
    key: &'a str,
    args: &'a Value,
    reply: Result<&'a CommandValue, &'a crate::api::CommandError>,
    best_effort: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), ()>> + Send + 'a>> {
    Box::pin(async move {
        let key_host = host.clone();
        let keys = match tokio::task::spawn_blocking(move || key_host.keys()).await {
            Ok(keys) => keys,
            Err(_) => return if best_effort { Ok(()) } else { Err(()) },
        };
        match super::command_receipts::record_parts(&keys, key, args, reply).await {
            Ok(()) => Ok(()),
            Err(()) if best_effort => Ok(()),
            Err(()) => Err(()),
        }
    })
}

/// Returns `true` when a persisted `ForkThread` `Ok(thread_id)` receipt must fall through to
/// `fork::coordinator::fork_thread` instead of short-circuiting:
/// - the target card is absent while a saved `worktree-launch/<id>.json` still exists (crash or
///   deletion before card creation must restore the card and snapshot from the saved launch), or
/// - this is a worktree fork whose workspace preparation is not yet `Ready` (retry must still
///   verify the saved launch file exists and fail closed if it is missing).
fn fork_replay_needs_recovery(host: &Host, has_worktree: bool, target_id: &ThreadId) -> bool {
    let card = match host.inner.store.card_checked(target_id) {
        Ok(card) => card,
        Err(_) => return true,
    };
    match card {
        None => match crate::worktree::wiring::load_launch(&host.inner.opts.data_dir, target_id) {
            Ok(Some(_)) | Err(_) => true,
            Ok(None) => false,
        },
        Some(card) => {
            if !has_worktree {
                return false;
            }
            card.workspace.as_ref().is_none_or(|ws| {
                ws.preparation.is_some()
                    && ws.preparation != Some(goat2_contracts::WorktreePreparation::Ready)
            })
        }
    }
}

#[inline(never)]
fn box_find_command_receipt<'a>(
    host: &'a Host,
    key: &'a str,
    args: &'a Value,
    best_effort: bool,
    fork_worktree: Option<bool>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<Box<CommandReply>>> + Send + 'a>> {
    Box::pin(find_command_receipt(
        host,
        key,
        args,
        best_effort,
        fork_worktree,
    ))
}

async fn find_command_receipt(
    host: &Host,
    key: &str,
    args: &Value,
    best_effort: bool,
    fork_worktree: Option<bool>,
) -> Option<Box<CommandReply>> {
    if host.inner.dedupe.lock().expect("dedupe").get(key).is_some() {
        return None;
    }
    let key_host = host.clone();
    let Ok(keys) = tokio::task::spawn_blocking(move || key_host.keys()).await else {
        return if best_effort {
            None
        } else {
            Some(Box::new(Err(command_error(
                Reason::NotAvailable,
                "command receipt store unavailable",
            ))))
        };
    };
    match super::command_receipts::lookup(&keys, key, args).await {
        Ok(None) => None,
        Ok(Some(super::command_receipts::Found::Conflict)) => Some(Box::new(Err(command_error(
            Reason::IdempotencyConflict,
            "clientRequestId was already used with different arguments",
        )))),
        Ok(Some(super::command_receipts::Found::Replay(reply))) => {
            if let Some(has_worktree) = fork_worktree
                && let Ok(val) = reply.as_ref()
                && let Some(target_id) = val.thread_id.clone()
            {
                let check_host = host.clone();
                let needs_recovery = tokio::task::spawn_blocking(move || {
                    fork_replay_needs_recovery(&check_host, has_worktree, &target_id)
                })
                .await
                .unwrap_or(true);
                if needs_recovery {
                    return None;
                }
            }
            host.inner.dedupe.lock().expect("dedupe").insert(
                key.to_owned(),
                DedupeEntry {
                    args: Some(args.clone()),
                    rebuilt: None,
                    reply: (*reply).clone(),
                    rerun: false,
                },
            );
            Some(Box::new(reply.map(|mut value| {
                value.deduped = Some(true);
                value
            })))
        }
        Err(()) if best_effort => None,
        Err(()) => Some(Box::new(Err(command_error(
            Reason::NotAvailable,
            "command receipt store unavailable",
        )))),
    }
}

/// Keep a command's reply under its clientRequestId and answer it. A refusal of a passing
/// condition only reserves the key with its arguments ([passing_refusal]): a repeat with the same
/// arguments runs again, one with other arguments is a conflict. Only a new key may evict, so a
/// repeat never clears the cache.
// The reply type is the contract's (see [change] for clippy's 128-byte limit).
#[allow(clippy::result_large_err)]
fn remember(
    host: &Host,
    key: String,
    args: Value,
    executed: Executed,
    pathless_cache: bool,
    read_only: bool,
) -> CommandReply {
    // A read-only command (get_turn_item) keeps no reply: the key and arguments only, rerun.
    let rerun = read_only || passing_refusal(&executed);
    let reply = executed.map_err(|refused| refused.error);
    let cached = if read_only {
        Ok(CommandValue::default())
    } else if pathless_cache {
        without_saved_path(&reply)
    } else {
        reply.clone()
    };
    let mut dedupe = host.inner.dedupe.lock().expect("dedupe");
    let entry = DedupeEntry {
        args: Some(args),
        rebuilt: None,
        reply: cached,
        rerun,
    };
    if read_only
        && matches!(
            entry
                .args
                .as_ref()
                .and_then(|a| a.get("type"))
                .and_then(Value::as_str),
            Some(
                "get_turn_item"
                    | "memory_turn_receipt"
                    | "create_asset_url"
                    | "browse_directory"
                    | "list_bot_notes"
                    | "list_bot_proposals"
                    | "search_acp_registry"
                    | "computer_use_permissions"
            )
        )
    {
        dedupe.insert_read(key, entry);
    } else {
        dedupe.insert(key, entry);
    }
    reply
}

/// create_phone_invite's refusals: fixed text, never the QR; nothing was made, so a resend runs again.
fn invite_refusal(e: crate::phones::InviteError) -> Refused {
    use crate::phones::InviteError;
    match e {
        InviteError::Full => Refused::passing(
            Reason::PhonesFull,
            "this machine lists the most phones it can",
        ),
        InviteError::NotAvailable => Refused::passing(
            Reason::NotAvailable,
            "this machine's Pen service is not running",
        ),
        InviteError::NoRelay => Refused::passing(
            Reason::NotAvailable,
            "none of this machine's relays is one a phone may dial",
        ),
        InviteError::NoPath => Refused::passing(
            Reason::NotAvailable,
            "this machine has no relay a phone may dial and no private or Tailscale address",
        ),
        InviteError::Node => {
            Refused::passing(Reason::NotAvailable, "the Pen node did not take the invite")
        }
    }
}

fn store_error(e: StoreError) -> crate::api::CommandError {
    match e {
        StoreError::ThreadMissing(id) => {
            command_error(Reason::ThreadNotFound, format!("thread {id} not found"))
        }
        other => command_error(Reason::Internal, other.to_string()),
    }
}

struct ThreadCheckout {
    raw_cwd: String,
    canonical_cwd: std::path::PathBuf,
    workspace: goat2_contracts::ThreadWorkspace,
}

async fn matching_thread_checkout(
    host: &Host,
    thread_id: Option<&ThreadId>,
    repo_root: Option<&std::path::Path>,
) -> Option<ThreadCheckout> {
    let id = thread_id?;
    let card = host.inner.store.card(id)?;
    let workspace = card.workspace.clone()?;
    let raw_cwd = card.resolved_cwd().to_owned();
    let warn = |stage: &'static str| {
        tracing::warn!(thread_id = %id, stage, "could not determine thread checkout");
    };
    let cwd = canonical_bounded(std::path::Path::new(&raw_cwd))
        .await
        .map_err(|_| warn("thread_cwd"))
        .ok()?;
    let root = host
        .inner
        .forge
        .git_worktree_root(&cwd)
        .await
        .map_err(|_| warn("thread_git_root"))
        .ok()?;
    let root = canonical_bounded(&root)
        .await
        .map_err(|_| warn("thread_git_root_path"))
        .ok()?;
    let command_root = canonical_bounded(repo_root?)
        .await
        .map_err(|_| warn("command_git_root_path"))
        .ok()?;
    (root == command_root).then_some(ThreadCheckout {
        raw_cwd,
        canonical_cwd: cwd,
        workspace,
    })
}

/// `std::fs::canonicalize` off the runtime workers and bounded (fs_gate); a folder that does not
/// answer in time is an `io::ErrorKind::TimedOut` error.
async fn canonical_bounded(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    let probe_path = path.to_path_buf();
    goat2_host_worktree::fs_gate::probe(path, move || std::fs::canonicalize(&probe_path))
        .await
        .unwrap_or_else(|err| {
            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                err.to_string(),
            ))
        })
}

/// [canonical_bounded] for code that cannot await (a store write's decision): blocks the caller at
/// most the probe bound, and answers at once for a folder known not to answer.
fn canonical_blocking(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    let probe_path = path.to_path_buf();
    goat2_host_worktree::fs_gate::probe_blocking(path, move || std::fs::canonicalize(&probe_path))
        .unwrap_or_else(|err| {
            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                err.to_string(),
            ))
        })
}

/// A folder from a request made canonical, bounded: `workspace_not_responding` when it does not
/// answer, else `unavailable` as before.
async fn canonical_request_folder(path: &std::path::Path) -> Result<std::path::PathBuf, Refused> {
    canonical_bounded(path).await.map_err(|err| {
        Refused::passing_error(if err.kind() == std::io::ErrorKind::TimedOut {
            command_error(Reason::WorkspaceNotResponding, err.to_string())
        } else {
            command_error(Reason::NotAvailable, "Workspace folder is unavailable.")
        })
    })
}

fn worktree_target_error(err: std::io::Error) -> CommandError {
    if err.kind() == std::io::ErrorKind::TimedOut {
        command_error(Reason::WorkspaceNotResponding, err.to_string())
    } else {
        command_error(Reason::InvalidRequest, "worktree path does not exist")
    }
}

async fn record_git_branch(
    host: &Host,
    thread_id: Option<&ThreadId>,
    checkout: Option<&ThreadCheckout>,
    branch: &str,
) -> Result<(), StoreError> {
    let Some(id) = thread_id else {
        return Ok(());
    };
    let Some(checkout) = checkout else {
        return Ok(());
    };
    // A folder that does not answer records nothing; this bounded probe off the workers also marks
    // it, so the check under the store's write below answers at once instead of waiting.
    if let Some(card) = host.inner.store.card(id)
        && let Err(err) = canonical_bounded(std::path::Path::new(card.resolved_cwd())).await
        && err.kind() == std::io::ErrorKind::TimedOut
    {
        return Ok(());
    }
    host.append_decided(id, |card| {
        let Some(mut workspace) = card.workspace.clone() else {
            return Vec::new();
        };
        let matches = card.resolved_cwd() == checkout.raw_cwd
            && workspace.root == checkout.workspace.root
            && workspace.worktree_path == checkout.workspace.worktree_path
            && workspace.mode == checkout.workspace.mode
            && workspace.managed == checkout.workspace.managed
            && workspace.repository == checkout.workspace.repository;
        // Resolved where the record is decided, as before the bounded probes: a link retargeted
        // since the checkout (or since the probe above) is caught. Bounded (fs_gate): a folder that
        // stopped answering refuses within the probe bound, at once when it is known not to answer.
        let same_checkout = match canonical_blocking(std::path::Path::new(card.resolved_cwd())) {
            Ok(current) => current == checkout.canonical_cwd,
            Err(err) => err.kind() == std::io::ErrorKind::NotFound,
        };
        if !matches || !same_checkout || workspace.branch.as_deref() == Some(branch) {
            return Vec::new();
        }
        workspace.branch = Some(branch.to_owned());
        vec![crate::worktree::wiring::workspace_changed(workspace)]
    })?;
    Ok(())
}

async fn change_thread_workspace(
    host: &Host,
    thread_id: &ThreadId,
    strategy: goat2_contracts::WorkspaceStrategy,
    expected_path: Option<Option<goat2_contracts::AbsoluteWorktreePath>>,
    expected_branch: Option<Option<goat2_contracts::GitRefName>>,
    restrict_workspace: bool,
) -> Executed {
    use goat2_contracts::{ThreadEnvMode, ThreadWorkspace, WorkspaceStrategy, WorktreePreparation};
    let _change = crate::worktree::wiring::WorkspaceChangeGuard::acquire(host, thread_id)
        .ok_or_else(|| {
            Refused::passing(
                Reason::ThreadRunning,
                "Another workspace change is in progress",
            )
        })?;
    let card = host
        .inner
        .store
        .card(thread_id)
        .ok_or_else(|| Refused::passing(Reason::ThreadNotFound, "no such thread"))?;
    crate::mcp::remote_dispatch::check_peer_workspace_binding(&card)
        .map_err(|error| Refused::from(*error))?;
    if card.archived_at.is_some() {
        return Err(Refused::passing(Reason::NotAllowed, "thread is archived"));
    }
    let previous = card.workspace.clone();
    let initial_root = previous
        .as_ref()
        .map_or_else(|| card.resolved_cwd().to_owned(), |w| w.root.clone());
    let (path, branch, local) = match strategy {
        WorkspaceStrategy::ExistingWorktree {
            worktree_path,
            branch,
        } => (std::path::PathBuf::from(worktree_path), branch, false),
        WorkspaceStrategy::Root { branch } => {
            (std::path::PathBuf::from(&initial_root), branch, true)
        }
        _ => {
            return Err(Refused::passing(
                Reason::InvalidRequest,
                "select an existing worktree",
            ));
        }
    };
    let source = std::path::PathBuf::from(card.resolved_cwd());
    let path = if local {
        host.inner
            .forge
            .git_worktree_root(&path)
            .await
            .map_err(|e| Refused::passing_error(crate::forge::ws::map_forge_error(e)))?
    } else {
        path
    };
    let target = canonical_bounded(&path)
        .await
        .map_err(|err| Refused::passing_error(worktree_target_error(err)))?;
    let target_text = target.to_str().ok_or_else(|| {
        Refused::passing(Reason::InvalidRequest, "worktree path is not valid UTF-8")
    })?;
    if restrict_workspace
        && !crate::forge::ws::inside_known_workspace(host, std::path::Path::new(target_text))
            .await
            .map_err(Refused::passing_error)?
    {
        return Err(Refused::passing(
            Reason::NotAllowed,
            "target is outside known workspaces",
        ));
    }
    let lock = host
        .inner
        .forge
        .git_repository_lock(&source)
        .await
        .map_err(|e| Refused::passing_error(crate::forge::ws::map_forge_error(e)))?
        .ok_or_else(|| Refused::passing(Reason::InvalidRequest, "thread is not in a repository"))?;
    let _repo_guard = lock.lock_owned().await;
    let git = crate::worktree::git::Git::default();
    let source_common = crate::forge::git_actions::resolve_common_dir(&git, &source)
        .await
        .map_err(|_| {
            Refused::passing(Reason::InvalidRequest, "cannot resolve source repository")
        })?;
    let target_common = crate::forge::git_actions::resolve_common_dir(&git, &target)
        .await
        .map_err(|_| {
            Refused::passing(Reason::InvalidRequest, "cannot resolve target repository")
        })?;
    if source_common.is_none() || source_common != target_common {
        return Err(Refused::passing(
            Reason::InvalidRequest,
            "target is not in the thread's repository",
        ));
    }
    let records = crate::worktree::list::list_worktrees(&git, "thread.workspace.rebind", &source)
        .await
        .map_err(|_| {
            Refused::passing(Reason::InvalidRequest, "cannot list repository worktrees")
        })?;
    let deadline = tokio::time::Instant::now() + 2 * goat2_host_worktree::fs_gate::PROBE_TIMEOUT;
    let scan = async {
        let mut skipped = None;
        for r in records.iter().filter(|r| !r.bare && !r.prunable) {
            match canonical_bounded(&r.path).await {
                Ok(path) if path == target => return Ok(Some(r)),
                Err(err) if err.kind() == std::io::ErrorKind::TimedOut => skipped = Some(err),
                _ => {}
            }
        }
        match skipped {
            Some(err) => Err(err),
            None => Ok(None),
        }
    };
    let found = tokio::time::timeout_at(deadline, scan)
        .await
        .map_err(|_| {
            Refused::passing(
                Reason::WorkspaceNotResponding,
                "Worktree list did not respond in time.",
            )
        })?
        .map_err(|err| Refused::passing_error(worktree_target_error(err)))?;
    let record = found.ok_or_else(|| {
        Refused::passing(
            Reason::InvalidRequest,
            "target is not a registered worktree of this repository",
        )
    })?;
    if branch
        .as_ref()
        .is_some_and(|b| record.branch.as_deref() != Some(b.as_str()))
    {
        return Err(Refused::passing(
            Reason::InvalidRequest,
            "target worktree branch changed",
        ));
    }
    host.stop_idle_session_for_workspace(thread_id)
        .await
        .map_err(|_| {
            Refused::passing(
                Reason::ThreadRunning,
                "Stop the thread before changing its worktree.",
            )
        })?;
    let _fence = host.fence_lock(thread_id).lock_owned().await;
    if host
        .inner
        .runtime
        .lock()
        .expect("runtime")
        .get(thread_id)
        .is_some_and(|rt| rt.fenced.is_some())
    {
        return Err(Refused::passing(
            Reason::RestartRequired,
            "The thread log failed to write; restart the host.",
        ));
    }
    let mut refusal = None;
    host.append_decided(thread_id, |current| {
        let mut workspace = current
            .workspace
            .clone()
            .unwrap_or_else(|| ThreadWorkspace {
                mode: ThreadEnvMode::Local,
                root: initial_root.clone(),
                worktree_path: None,
                branch: None,
                base_ref: None,
                managed: false,
                preparation: None,
                note: None,
                repository: None,
                same_repository: None,
            });
        if current.archived_at.is_some() {
            refusal = Some((Reason::NotAllowed, "thread is archived"));
            return vec![];
        }
        if crate::worktree::restore::card_is_busy(host, current) {
            refusal = Some((
                Reason::ThreadRunning,
                "Stop the thread before changing its worktree.",
            ));
            return vec![];
        }
        if current.workspace != previous
            || current.resolved_cwd() != card.resolved_cwd()
            || expected_path.as_ref().is_some_and(|v| {
                v.as_ref().map(|p| p.0.as_str()) != workspace.worktree_path.as_deref()
            })
            || expected_branch
                .as_ref()
                .is_some_and(|v| v.as_ref().map(|b| b.as_str()) != workspace.branch.as_deref())
        {
            refusal = Some((Reason::InvalidRequest, "thread workspace changed; retry"));
            return vec![];
        }
        workspace.mode = if local {
            ThreadEnvMode::Local
        } else {
            ThreadEnvMode::Worktree
        };
        workspace.worktree_path = (!local).then(|| target.to_string_lossy().into_owned());
        workspace.branch.clone_from(&record.branch);
        workspace.managed = false;
        workspace.preparation = Some(WorktreePreparation::Ready);
        workspace.same_repository = Some(true);
        vec![crate::worktree::wiring::workspace_changed(workspace)]
    })
    .map_err(store_error)?;
    if let Some((reason, message)) = refusal {
        return Err(Refused::passing(reason, message));
    }
    Ok(CommandValue::default())
}

/// Phone authorization is checked before command dedupe, so a local UI's cached result cannot
/// grant a phone access to an unknown checkout using the same request id.
async fn authorize_phone_workspace_change(
    host: &Host,
    frame: &Command,
) -> Result<(), CommandError> {
    let Command::ChangeThreadWorkspace {
        thread_id,
        workspace_strategy,
        ..
    } = frame
    else {
        return Ok(());
    };
    let card = host
        .inner
        .store
        .card(thread_id)
        .ok_or_else(|| command_error(Reason::ThreadNotFound, "no such thread"))?;
    let path = match workspace_strategy {
        goat2_contracts::WorkspaceStrategy::ExistingWorktree { worktree_path, .. } => {
            std::path::PathBuf::from(worktree_path)
        }
        goat2_contracts::WorkspaceStrategy::Root { .. } => {
            let root = card
                .workspace
                .as_ref()
                .map_or_else(|| card.resolved_cwd(), |workspace| workspace.root.as_str());
            host.inner
                .forge
                .git_worktree_root(std::path::Path::new(root))
                .await
                .map_err(crate::forge::ws::map_forge_error)?
        }
        _ => {
            return Err(command_error(
                Reason::InvalidRequest,
                "select an existing worktree",
            ));
        }
    };
    let target = canonical_bounded(&path)
        .await
        .map_err(worktree_target_error)?;
    let target = target
        .to_str()
        .ok_or_else(|| command_error(Reason::InvalidRequest, "worktree path is not valid UTF-8"))?;
    if !crate::forge::ws::inside_known_workspace(host, std::path::Path::new(target)).await? {
        return Err(command_error(
            Reason::NotAllowed,
            "target is outside known workspaces",
        ));
    }
    Ok(())
}

/// [create_attachment_upload] built in its own frame and boxed: built inline, its temporaries
/// would sit in [execute]'s poll frame, which debug builds keep for every arm at once (a merge
/// test overflowed its 2 MiB stack).
#[inline(never)]
fn create_attachment_upload_boxed(
    host: &Host,
    client_request_id: String,
    thread_id: Option<ThreadId>,
    attachment: goat2_contracts::AttachmentUploadRequest,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<CommandValue, Refused>> + Send + '_>>
{
    Box::pin(create_attachment_upload(
        host,
        client_request_id,
        thread_id,
        attachment,
    ))
}

/// create_attachment_upload_url (C5-36). The thread's upload record (the draft area's, without a
/// thread) keeps the answer, so the same key replays it after a restart or once the command cache
/// let it go, also after the URL expired; other arguments under it are a conflict.
async fn create_attachment_upload(
    host: &Host,
    client_request_id: String,
    thread_id: Option<ThreadId>,
    attachment: goat2_contracts::AttachmentUploadRequest,
) -> Result<CommandValue, Refused> {
    use crate::assets::uploads::CreateError;
    // Without a thread: a new-thread draft, bound by the first input that names it.
    if let Some(thread_id) = &thread_id
        && host.inner.store.card(thread_id).is_none()
    {
        return Err(command_error(Reason::ThreadNotFound, "thread not found").into());
    }
    let uploads = host.inner.uploads.clone();
    let made = tokio::task::spawn_blocking(move || {
        uploads.create(thread_id.as_ref(), &client_request_id, attachment)
    })
    .await
    .map_err(|_| command_error(Reason::Internal, "the upload could not be prepared"))?;
    match made {
        Ok(url) => Ok(CommandValue {
            attachment_upload: Some(url),
            ..Default::default()
        }),
        Err(CreateError::ThreadNotFound) => {
            Err(command_error(Reason::ThreadNotFound, "thread not found").into())
        }
        Err(CreateError::Conflict) => Err(command_error(
            Reason::IdempotencyConflict,
            "clientRequestId was already used with different arguments",
        )
        .into()),
        // Nothing was kept: a resend runs again.
        Err(CreateError::Storage) => Err(Refused::passing(
            Reason::Internal,
            "the upload could not be prepared",
        )),
    }
}

/// [resolve_attachments] for send_input, marking them sent, in its own frame (\`#[inline(never)]\`,
/// a boxed refusal): [execute]'s debug poll frame keeps every arm's temporaries, and a merge test
/// runs it on a 2 MiB stack.
#[inline(never)]
fn resolve_attachments_in_place(
    host: &Host,
    thread_id: &ThreadId,
    attachments: &mut Vec<ChatAttachment>,
    bound: &mut (Vec<String>, u64),
    marked: &mut (Vec<String>, u64),
    key: &str,
) -> Option<Box<Refused>> {
    match resolve_attachments(
        host,
        Some(thread_id),
        std::mem::take(attachments),
        true,
        Some(key),
    ) {
        Ok(resolved) => {
            *attachments = resolved.attachments;
            *bound = (resolved.bound, resolved.attempt);
            *marked = (resolved.marked, resolved.marked_at);
            if !marked.0.is_empty() {
                host.inner.uploads.run_after_mark_for_tests();
            }
            // Tests: an input refused (passing) right after its drafts were bound.
            if !bound.0.is_empty() && host.inner.uploads.take_refusal_for_tests() {
                settle_binding(host, thread_id, bound, key, false);
                bound.0.clear();
                return Some(Box::new(Refused::passing(
                    Reason::NotAvailable,
                    "refused for a test",
                )));
            }
            None
        }
        Err(refused) => Some(Box::new(refused)),
    }
}

/// After the input that bound drafts answered (C5-36): accepted, its line is in the log, so the
/// bindings are final at once; refused, a task settles them off the command lock from whether
/// the input's line was written ([input_written]): not written, they are undone and the drafts
/// free; written (a refusal after the append), final.
#[inline(never)]
fn settle_binding(
    host: &Host,
    thread_id: &ThreadId,
    bound: &(Vec<String>, u64),
    client_request_id: &str,
    accepted: bool,
) {
    let (bound, attempt) = (&bound.0, bound.1);
    if bound.is_empty() {
        return;
    }
    if accepted {
        host.inner
            .uploads
            .settle_binding(thread_id, bound, client_request_id, attempt, true);
        return;
    }
    let owned = host.clone();
    let thread_id = thread_id.clone();
    let bound = bound.to_vec();
    let key = client_request_id.to_string();
    let task = tokio::spawn(async move {
        let _ = tokio::task::spawn_blocking(move || {
            let written = input_written(&owned, &thread_id, &key);
            owned
                .inner
                .uploads
                .settle_binding(&thread_id, &bound, &key, attempt, written);
        })
        .await;
    });
    host.track(&task);
}

/// Whether the input with this clientRequestId is in the thread's log: the command cache first
/// (an answered input), the log only on a miss. Never call it under the command lock.
pub(crate) fn input_written(host: &Host, thread_id: &ThreadId, key: &str) -> bool {
    let cached = host.inner.dedupe.lock().expect("dedupe").get(key);
    if let Some(entry) = cached
        && let Ok(value) = &entry.reply
        && value.thread_id.as_ref() == Some(thread_id)
        && value.input_id.is_some()
    {
        return true;
    }
    match host.inner.store.read_after(thread_id, 0) {
        Ok(lines) => lines
            .iter()
            .any(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.client_request_id == key)),
        // Unreadable: kept bound (never bound twice; the thread can still send it).
        Err(error) => {
            tracing::warn!(thread = %thread_id, %error, "draft binding settled without reading the thread log");
            true
        }
    }
}

/// Tentative draft bindings left by a crash or a refused input (none in flight in this process),
/// at least `older_than_ms` old, settled from the thread logs (startup: any age; the sweep: an
/// hour). Off the command lock.
pub(crate) async fn settle_tentative_bindings(host: &Host, older_than_ms: Option<u64>) {
    let uploads = host.inner.uploads.clone();
    let pending = tokio::task::spawn_blocking(move || uploads.tentative_bindings(older_than_ms))
        .await
        .unwrap_or_default();
    for (thread_id, key, attempt, ids) in pending {
        let host = host.clone();
        let _ = tokio::task::spawn_blocking(move || {
            // A thread that is gone has no line: the binding is undone.
            let written = host.inner.store.card(&thread_id).is_some()
                && input_written(&host, &thread_id, &key);
            host.inner
                .uploads
                .settle_binding(&thread_id, &ids, &key, attempt, written);
        })
        .await;
    }
}

/// start_thread's attachments checked before its thread exists: each must be a draft upload no
/// thread bound yet (C5-36). Its own frame, as [resolve_attachments_in_place].
#[inline(never)]
fn check_draft_attachments(host: &Host, attachments: &[ChatAttachment]) -> Option<Box<Refused>> {
    resolve_attachments(host, None, attachments.to_vec(), false, None)
        .err()
        .map(Box::new)
}

/// An input's attachments resolved from the host's upload records (C5-36, assets/uploads.rs):
/// `invalid_request` for the per-input limits, an attachment other than its upload or a draft
/// another thread bound; `not_found` / `attachment_not_uploaded` for an id with no finished
/// upload there. With `mark`, each is recorded as sent and each draft bound to the thread.
/// Synchronous, as this arm's other store reads are: one small record read and, with `mark`,
/// one synced write. An await here grew [execute]'s debug future past a merge test's 2 MiB stack.
#[allow(clippy::result_large_err)]
fn resolve_attachments(
    host: &Host,
    thread_id: Option<&ThreadId>,
    sent: Vec<ChatAttachment>,
    mark: bool,
    key: Option<&str>,
) -> Result<crate::assets::uploads::Resolved, Refused> {
    use crate::assets::uploads::ResolveError;
    if sent.is_empty() {
        return Ok(Default::default());
    }
    if let Some(thread_id) = thread_id
        && host.inner.store.card(thread_id).is_none()
    {
        return Err(command_error(Reason::ThreadNotFound, "thread not found").into());
    }
    let resolved = host
        .inner
        .uploads
        .resolve_for_send(thread_id, &sent, mark, key);
    resolved.map_err(|e| match e {
        ResolveError::NotUploaded => {
            command_error(Reason::AttachmentNotUploaded, e.to_string()).into()
        }
        ResolveError::Storage => Refused::passing(Reason::Internal, e.to_string()),
        ResolveError::TooMany
        | ResolveError::ImagesTooLarge
        | ResolveError::Duplicate
        | ResolveError::Mismatch
        | ResolveError::OtherThread => command_error(Reason::InvalidRequest, e.to_string()).into(),
    })
}

pub(super) fn admit_child(
    host: &Host,
    parent: ThreadId,
    request_id: &str,
) -> Result<(ParentRef, ThreadCard, super::ChildReservation), Box<Refused>> {
    let card = host.inner.store.card(&parent).ok_or_else(|| {
        Box::new(Refused::from(command_error(
            Reason::ThreadNotFound,
            "parent not found",
        )))
    })?;
    if card.kind == ThreadKind::Worker {
        return Err(Box::new(Refused::from(command_error(
            Reason::NotAllowed,
            "a worker cannot have children (depth 1)",
        ))));
    }
    let reservation = host.reserve_child(&parent).ok_or_else(|| {
        Box::new(Refused::passing(
            Reason::ChildBudget,
            host.child_budget_message(),
        ))
    })?;
    Ok((
        ParentRef {
            thread_id: parent,
            by_item_id: ItemId::new(format!("ui:{request_id}")),
        },
        card,
        reservation,
    ))
}

pub(super) fn record_child_started(
    host: &Host,
    parent: &ParentRef,
    child: &ThreadId,
    task: String,
) -> Result<(), Box<CommandError>> {
    host.append(
        &parent.thread_id,
        vec![LogEvent::ChildStarted(ChildStarted {
            child_thread_id: child.clone(),
            task,
            by_item_id: parent.by_item_id.clone(),
        })],
    )
    .map_err(|error| Box::new(store_error(error)))?;
    Ok(())
}

/// Ask an actor and wait for its answer.
pub(crate) async fn ask<T>(
    host: &Host,
    id: &ThreadId,
    make: impl FnOnce(oneshot::Sender<Result<T, Refusal>>) -> Msg,
) -> Result<T, Refusal> {
    let (tx, rx) = oneshot::channel();
    // Inside an MCP call of the Pool's main bot (GOAT2_POOL=1) the message carries the call's
    // brain deadline to the actor, which checks it when it takes the message and right before
    // its effect.
    let deadline = goat2_host_ports::brain_deadline::call_brain_deadline();
    let msg = match deadline {
        Some(deadline) => Msg::Fenced(deadline, Box::new(make(tx))),
        None => make(tx),
    };
    if !host.send(id, msg) {
        return Err(Refusal::new(
            Reason::ThreadNotFound,
            format!("thread {id} not found"),
        ));
    }
    rx.await.unwrap_or_else(|_| {
        Err(match deadline {
            // Dropped unanswered: the actor took it after the deadline.
            Some(d) if d.passed() => Refusal::new(Reason::BrainFenced, BRAIN_PERMIT_RAN_OUT),
            _ => Refusal::new(Reason::Internal, "the thread's actor stopped"),
        })
    })
}

/// A thread write of the Pool's main bot taken after its MCP call's brain deadline (GOAT2_POOL=1).
pub(crate) const BRAIN_PERMIT_RAN_OUT: &str =
    "not done: this machine's Pool brain permit ran out before the thread took it";

/// The per-thread fence that serializes a thread's model changes (ChangeThread) and bot
/// reconciliation without making other threads wait.
pub(crate) fn change_fence(host: &Host, thread_id: &ThreadId) -> Arc<tokio::sync::Mutex<()>> {
    let mut fences = host.inner.change_fences.lock().expect("change fences");
    fences.retain(|_, lock| lock.strong_count() > 0);
    if let Some(lock) = fences.get(thread_id).and_then(std::sync::Weak::upgrade) {
        lock
    } else {
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        fences.insert(thread_id.clone(), Arc::downgrade(&lock));
        lock
    }
}

/// Settings for a new thread.
pub(crate) struct NewThread {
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

/// Refusal text for a `botWorkKind` argument from a caller that is not a bot's thread.
pub(crate) const BOT_WORK_KIND_NOT_A_BOT: &str =
    "botWorkKind is only for work a bot's thread starts; leave it out";

/// Whether `card` is a bot's thread for [bot_work_kind_for] (S1b), from provenance the host
/// itself recorded: a registered bot's own session thread; one of that bot's channel
/// conversations (a `kind: bot` thread whose parent is the same bot's session thread, as the
/// Slack runtime creates them; a person's `start_thread` gives a `bot` thread no parent); or a
/// thread the host stamped with a `botWorkKind` when a bot's thread started it (here or on a
/// peer that checked its caller). A card's `botId` alone does not count: a person's
/// `start_thread` may set it on a user thread.
pub(crate) fn is_bot_work_caller(host: &Host, card: &ThreadCard) -> bool {
    card.bot_work_kind.is_some()
        || crate::bot::registry::is_bot_thread(host, &card.id)
        || (card.kind == ThreadKind::Bot
            && card.parent.as_ref().is_some_and(|parent| {
                crate::bot::registry::bot_of_thread(host, &parent.thread_id)
                    .is_some_and(|bot| card.bot_id.as_ref() == Some(&bot.bot_id))
            }))
}

/// The `botWorkKind` a new thread records (S1b, owner decision D5); `bot_caller` is
/// [is_bot_work_caller] of the starting thread. For a bot, its explicit kind wins; without one
/// the host records GOAT 1's rule (goat `apps/server/src/mcp/ThreadLaunchMcpService.ts:400-412`,
/// `toolkits/ssh/handlers.ts:433-441` @916b5ccc1b2): `coding` when the thread gets its own
/// worktree (`worktree`, false for Scratch), else `general`. Another caller records nothing,
/// and naming a kind is refused with [BOT_WORK_KIND_NOT_A_BOT]. Never read from the title or
/// the provider.
pub(crate) fn bot_work_kind_for(
    bot_caller: bool,
    requested: Option<goat2_contracts::BotWorkKindKnown>,
    worktree: bool,
) -> Result<Option<goat2_contracts::BotWorkKind>, &'static str> {
    use goat2_contracts::BotWorkKind;
    match (bot_caller, requested) {
        (false, Some(_)) => Err(BOT_WORK_KIND_NOT_A_BOT),
        (false, None) => Ok(None),
        (true, Some(kind)) => Ok(Some(kind.into())),
        (true, None) if worktree => Ok(Some(BotWorkKind::Coding)),
        (true, None) => Ok(Some(BotWorkKind::General)),
    }
}

/// Create a thread; `id` = a derived id (idempotency key) or a new random one.
pub(crate) fn create_thread(
    host: &Host,
    id: Option<ThreadId>,
    t: NewThread,
) -> Result<ThreadCard, StoreError> {
    create_thread_with_workspace(host, id, t, None)
}

/// Create a thread with an optional workspace strategy recorded atomically on its initial card.
pub(crate) fn create_thread_with_workspace(
    host: &Host,
    id: Option<ThreadId>,
    t: NewThread,
    workspace: Option<(&std::path::Path, goat2_contracts::WorkspaceStrategy)>,
) -> Result<ThreadCard, StoreError> {
    create_thread_with_workspace_and_capabilities(host, id, t, workspace, None)
}

pub(crate) fn create_thread_with_workspace_and_capabilities(
    host: &Host,
    id: Option<ThreadId>,
    mut t: NewThread,
    workspace: Option<(&std::path::Path, goat2_contracts::WorkspaceStrategy)>,
    requested: Option<goat2_contracts::bot::BotSessionCapabilities>,
) -> Result<ThreadCard, StoreError> {
    let id = id.unwrap_or_else(|| ThreadId::new(new_id("thr")));
    let capability_ceiling = crate::bot::capabilities::spawn_ceiling(host, &id, &t, requested);
    // Every new thread (a remote peer's launch too) is created here, on the host that runs it.
    crate::worktree::home_path::expand_engine_folder(&mut t.engine);
    let follow_up_mode = match &t.kind {
        ThreadKind::Bot | ThreadKind::Unknown(_) => FollowUpMode::Followup,
        ThreadKind::Worker | ThreadKind::User => FollowUpMode::Steer,
    };
    let mut staged_launch = false;
    let workspace = match workspace {
        Some((root, strategy)) => {
            let expand = crate::worktree::home_path::expand_home_path;
            let root = root.to_str().map_or_else(|| root.to_path_buf(), expand);
            let initial =
                crate::worktree::wiring::stage_initial_workspace(host, &id, &root, strategy)?;
            staged_launch = initial.preparation.is_some();
            Some(initial)
        }
        None => None,
    };
    let appended = match host.create(
        &id,
        ThreadCreated {
            capability_ceiling,
            kind: t.kind,
            title: t.title,
            project_id: t.project_id,
            bot_id: t.bot_id,
            parent: t.parent,
            launched_by: t.launched_by,
            bot_work_kind: t.bot_work_kind,
            side_chat_of: t.side_chat_of,
            forked_from: None,
            engine_ref: None,
            workspace,
            client_request_id: None,
            request_hash: None,
            engine: t.engine,
            follow_up_mode,
        },
    ) {
        Ok(appended) => appended,
        Err(err) => {
            if staged_launch && !matches!(err, StoreError::ThreadExists(_)) {
                crate::worktree::wiring::rollback_staged_workspace(host, &id);
            }
            return Err(err);
        }
    };
    Ok(appended.card)
}

/// v1 `DEFAULT_RUNTIME_MODE` (`packages/contracts/src/providerPolicy.ts:32`).
pub(crate) const DEFAULT_RUNTIME_MODE: RuntimeMode = RuntimeMode::FullAccess;

/// The runtime mode a new thread starts with (owner decision 2026-11-29, docs/DECISIONS.md):
/// the mode the start names, else the parent's when there is one (a child never starts above a
/// parent a person lowered), else full-access. A parent mode this build does not know counts as
/// approval-required, never as more.
pub(crate) fn start_runtime_mode(
    chosen: Option<RuntimeMode>,
    parent: Option<&RuntimeMode>,
) -> RuntimeMode {
    match (chosen, parent) {
        (Some(mode), _) => mode,
        (None, Some(RuntimeMode::Unknown(_))) => RuntimeMode::ApprovalRequired,
        (None, Some(parent)) => parent.clone(),
        (None, None) => DEFAULT_RUNTIME_MODE,
    }
}
/// v1 `DEFAULT_MODEL` for Codex (`packages/contracts/src/model.ts:126,143`).
pub(crate) const DEFAULT_CODEX_MODEL: &str = "gpt-6-astra";

pub(crate) fn engine_config(
    selection: &ModelSelection,
    runtime_mode: RuntimeMode,
    cwd: String,
) -> EngineConfig {
    EngineConfig {
        interaction_mode: None,
        provider_instance_id: selection.instance_id.clone(),
        model_selection: selection.clone(),
        runtime_mode,
        cwd,
    }
}

fn first_line_title(text: &str) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("New thread")
        .trim();
    goat2_contracts::text::clamp_chars(line, 80)
}

fn args_of(frame: &Command) -> Value {
    let mut value = serde_json::to_value(frame).unwrap_or(Value::Null);
    if let Some(obj) = value.as_object_mut() {
        obj.remove("reqId");
    }
    value
}

/// What the dedupe cache keeps of a command's arguments. A sign-in answer (an API key, terminal
/// input) and a set_provider_instance with environment values carry secrets: only a keyed
/// digest is kept, enough to tell a retry from a different request.
fn dedupe_args(frame: &Command) -> Value {
    // Defense-in-depth (docs/structure/71 I-3): secret commands bypass the dedupe cache altogether
    // and must never even be serialized into a temporary JSON value here.
    if matches!(
        frame,
        Command::AnswerSecretRequest { .. }
            | Command::ListSecrets { .. }
            | Command::CreateSecret { .. }
            | Command::RotateSecret { .. }
            | Command::RevokeSecret { .. }
            | Command::SlackChannel { .. }
    ) {
        return Value::Null;
    }
    let args = args_of(frame);
    let secret = match frame {
        Command::ProviderAuthRespond { .. } => true,
        // A file save (lane P3-F): the cache never keeps the file's contents, only a digest.
        Command::WorkspaceWriteFile { .. } => true,
        // Environment values and secret config keys (e.g. Antigravity apiKey, OpenCode
        // serverPassword) are write-only secrets.
        Command::SetProviderInstance {
            driver,
            environment,
            config,
            ..
        } => {
            environment.iter().any(|e| e.value.is_some())
                || config.0.iter().any(|(k, v)| {
                    v.is_some()
                        && (crate::providers::settings::is_secret_config_key(driver, k)
                            || matches!(
                                k.as_str(),
                                crate::providers::settings::API_KEY
                                    | crate::providers::settings::SERVER_PASSWORD
                            ))
                })
        }
        // External MCP server upserts carry write-only env/header secrets: digest only.
        Command::UpsertMcpServer { .. } => true,
        // SSH host prepare may carry a Pen 2 join code secret: digest only.
        Command::SshHostPrepare {
            join_code: Some(_), ..
        } => true,
        _ => false,
    };
    if secret { digest_of(&args) } else { args }
}

/// SHA-256 over a random per-process key and the arguments: a short answer (such as y) cannot be
/// recovered from the cache by trying candidates.
fn digest_of(args: &Value) -> Value {
    use rand::RngCore;
    use sha2::Digest;
    static KEY: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    let key = KEY.get_or_init(|| {
        let mut key = [0u8; 32];
        rand::rng().fill_bytes(&mut key);
        key
    });
    let mut hasher = sha2::Sha256::new();
    hasher.update(key);
    hasher.update(serde_json::to_vec(args).unwrap_or_default());
    Value::String(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

#[allow(clippy::result_large_err)]
fn replay_client_settings(host: &Host, reply: CommandReply) -> CommandReply {
    let mut value = reply?;
    host.inner
        .appearance
        .verify_client_disk_exists()
        .map_err(|e| command_error(Reason::NotAvailable, e))?;
    let current = host
        .inner
        .appearance
        .read_preferences()
        .map_err(|e| command_error(Reason::NotAvailable, e))?;
    value.onboarding_started_at = current.onboarding_started_at;
    value.onboarding_completed_at = current.onboarding_completed_at;
    value.default_model_selection = current.default_model_selection;
    value.main_bot_model_chosen_by_person = WsHost::main_bot_model_chosen_by_person(host);
    value.deduped = Some(true);
    Ok(value)
}

/// Run one command with the dedupe rule.
#[derive(Debug, Clone)]
pub(crate) struct CallerRun {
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

#[inline(never)]
fn box_slack_channel_command<'a>(
    host: &'a Host,
    frame: Command,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(slack_channel_command(host, frame))
}

#[inline(never)]
fn box_managed_secret_command<'a>(
    host: &'a Host,
    frame: Command,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(handle_managed_secret_command(host, frame))
}

/// Defense in depth: a settings/provider command targeting another machine must be routed via
/// `remote_settings_rpc` (never silently applied to the local host). Kept out of
/// [handle_merge_back_inner] so it does not add a `CommandReply` slot to its debug stack frame.
#[inline(never)]
fn reject_unrouted_remote_settings(host: &Host, frame: &Command) -> Option<CommandError> {
    if let Some(machine) = goat2_host_peer::remote_settings::settings_machine(frame)
        .or_else(|| goat2_host_peer::remote_settings::provider_flow_machine(frame))
        && crate::api::WsHost::this_machine(host)
            .is_none_or(|local| local.node_id != machine.node_id)
    {
        return Some(command_error(
            Reason::InvalidRequest,
            "remote settings commands must be forwarded to the target machine",
        ));
    }
    None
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

#[inline(never)]
fn box_handle_merge_back_inner<'a>(
    host: &'a Host,
    frame: Command,
    caller_run: Option<CallerRun>,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    if let Some(err) = reject_unrouted_remote_settings(host, &frame) {
        return Box::pin(std::future::ready(Err(err)));
    }
    let mut frame = frame;
    if let Some(routed) = route_remote_projects(host, &mut frame) {
        return routed;
    }
    // GOAT Artifacts P1-C: a render open belongs to the UI connection that sent it (its bridge
    // handle ends with that connection), never deduplicated: every open is a new frame generation.
    if matches!(frame, Command::ArtifactRenderOpen { .. }) {
        let conn = conn_alive.map(|alive| (conn_id, alive));
        return Box::pin(async move {
            if caller_run.is_some() {
                return Err(command_error(
                    Reason::NotAllowed,
                    "a run cannot open an artifact frame",
                ));
            }
            host.artifact_render_open(conn, frame).await
        });
    }
    if matches!(
        frame,
        Command::MergeBack { .. }
            | Command::MemoryTurnReceipt { .. }
            | Command::HandoffTakeOver { .. }
            | Command::StopComputerUse { .. }
            | Command::ResumeComputerUse { .. }
    ) && goat2_host_peer::thread_commands::thread_command_machine(&frame).is_some()
    {
        return Box::pin(route_merge_receipts(
            host,
            frame,
            caller_run,
            conn_id,
            conn_alive,
            restrict_workspace,
        ));
    }
    // Workspace operations belong to the target host, including their read reservations,
    // idempotency receipts and phone authorization. Never consult a colliding local thread.
    if caller_run.is_none()
        && matches!(
            frame,
            Command::GetThreadWorkspaceStatus { .. }
                | Command::RestoreThreadWorkspace { .. }
                | Command::ChangeThreadWorkspace { .. }
                | Command::HandoffWorktree { .. }
                | Command::RemoveWorktree { .. }
        )
        && is_remote_control(host, &frame)
    {
        return Box::pin(forward_thread_command(host, frame, restrict_workspace));
    }
    Box::pin(handle_merge_back_inner(
        host,
        frame,
        caller_run,
        conn_id,
        conn_alive,
        restrict_workspace,
    ))
}

#[inline(never)]
async fn route_merge_receipts(
    host: &Host,
    mut frame: Command,
    caller_run: Option<CallerRun>,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> CommandReply {
    let machine = goat2_host_peer::thread_commands::thread_command_machine(&frame)
        .expect("machine checked before routing")
        .0
        .clone();
    if crate::mcp::remote_dispatch::local_device_id(host)
        .await
        .as_deref()
        == Some(machine.node_id.as_str())
    {
        goat2_host_peer::thread_commands::clear_thread_command_machine(&mut frame);
        return box_handle_merge_back_inner(
            host,
            frame,
            caller_run,
            conn_id,
            conn_alive,
            restrict_workspace,
        )
        .await;
    }
    if caller_run.is_some() {
        return Err(command_error(
            Reason::NotAllowed,
            "a run cannot control a thread on another machine",
        ));
    }
    Box::pin(forward_thread_command(host, frame, false)).await
}

#[inline(never)]
fn box_handle_read_command<'a>(
    host: &'a Host,
    key: String,
    frame: Command,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(handle_read_command(host, key, frame))
}

#[inline(never)]
fn box_execute<'a>(
    host: &'a Host,
    frame: Command,
    arrived: tokio::time::Instant,
    conn_id: u64,
    conn_alive: Option<&'a Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Executed> + Send + 'a>> {
    Box::pin(execute(
        host,
        frame,
        arrived,
        conn_id,
        conn_alive,
        restrict_workspace,
    ))
}

#[inline(never)]
fn box_remote_control_command<'a>(
    host: &'a Host,
    frame: Command,
    from_phone: bool,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<crate::api::CommandValue, Refused>> + Send + 'a>,
> {
    Box::pin(remote_control_command(host, frame, from_phone))
}

#[inline(never)]
fn box_execute_send_for<'a>(
    host: &'a Host,
    frame: Command,
    caller_run: CallerRun,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Executed> + Send + 'a>> {
    Box::pin(execute_send_for(host, frame, caller_run))
}

#[inline(never)]
fn box_refresh_command<'a>(
    host: &'a Host,
    frame: Command,
    key: String,
    arrived: tokio::time::Instant,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(refresh_command(host, frame, key, arrived))
}

#[inline(never)]
fn box_remote_side_chat_fork<'a>(
    host: &'a Host,
    frame: Command,
    from_run: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<CommandReply, Command>> + Send + 'a>>
{
    Box::pin(remote_side_chat_fork(host, frame, from_run))
}

#[inline(never)]
fn box_remote_secret_answer<'a>(
    host: &'a Host,
    frame: Command,
    from_run: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(remote_secret_answer(host, frame, from_run))
}

#[inline(never)]
fn box_answer_secret_request<'a>(
    host: &'a Host,
    thread_id: ThreadId,
    request_id: goat2_contracts::RequestId,
    answer: goat2_contracts::SecretRequestAnswer,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(answer_secret_request(host, thread_id, request_id, answer))
}

#[inline(never)]
fn box_forge_execute_read<'a>(
    host: &'a Host,
    request: crate::forge::ws::ForgeReadRequest,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(crate::forge::ws::execute_read(
        host,
        &host.inner.forge,
        request,
    ))
}

#[inline(never)]
fn box_ui_asset_url<'a>(
    host: &'a Host,
    machine: &'a goat2_contracts::MachineRef,
    frame: Command,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(crate::mcp::remote_dispatch::ui_asset_url(
        host, machine, frame,
    ))
}

#[inline(never)]
fn box_local_machine_start<'a>(
    host: &'a Host,
    frame: &'a mut Command,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
    Box::pin(local_machine_start(host, frame))
}

#[inline(never)]
fn spawn_memory_command_task(
    owned_host: Host,
    key: String,
    args: Value,
    frame: Command,
    command_label: &'static str,
    fresh_read: bool,
    answered: tokio::sync::watch::Sender<Option<CommandReply>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut finish = FinishInFlight {
            host: &owned_host,
            key: &key,
            answered: Some(answered),
            persist_unknown_on_drop: false,
            unknown_on_drop: true,
        };
        #[cfg(test)]
        pause_test_memory(&key).await;
        let executed = Box::pin(execute_11(&owned_host, frame)).await;
        let _guard = owned_host.inner.command_lock.lock(command_label).await;
        let reply = remember(&owned_host, key.clone(), args, executed, false, fresh_read);
        finish.answer(reply);
    })
}

#[inline(never)]
fn build_change_or_send_task(
    task_host: Host,
    frame: Command,
    caller_run: Option<CallerRun>,
    arrived: tokio::time::Instant,
    conn_id: u64,
    task_conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Executed> + Send>> {
    Box::pin(async move {
        match caller_run {
            Some(caller) if matches!(frame, Command::SendInput { .. }) => {
                box_execute_send_for(&task_host, frame, caller).await
            }
            _ => {
                box_execute(
                    &task_host,
                    frame,
                    arrived,
                    conn_id,
                    task_conn_alive.as_ref(),
                    restrict_workspace,
                )
                .await
            }
        }
    })
}

#[inline(never)]
fn spawn_change_or_send_task(
    owned_host: Host,
    task_key: String,
    args: Value,
    command_label: &'static str,
    change_fence: Option<tokio::sync::OwnedMutexGuard<()>>,
    answered: tokio::sync::watch::Sender<Option<CommandReply>>,
    task: std::pin::Pin<Box<dyn std::future::Future<Output = Executed> + Send>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let _change_fence = change_fence;
        let mut finish = FinishInFlight {
            host: &owned_host,
            key: &task_key,
            answered: Some(answered),
            persist_unknown_on_drop: false,
            unknown_on_drop: true,
        };
        let executed = task.await;
        let _guard = owned_host.inner.command_lock.lock(command_label).await;
        let reply = remember(&owned_host, task_key.clone(), args, executed, false, false);
        finish.answer(reply);
    })
}

fn is_managed_secret_command(frame: &Command) -> bool {
    matches!(
        frame,
        Command::ListSecrets { .. }
            | Command::CreateSecret { .. }
            | Command::RotateSecret { .. }
            | Command::RevokeSecret { .. }
    )
}

fn is_reserved_read_command(frame: &Command) -> bool {
    matches!(
        frame,
        Command::ListWorktrees { .. }
            | Command::ListDeleteReceipts { .. }
            | Command::GetMachineNewThreadOptions { .. }
            | Command::ListComputerUseApps { .. }
            | Command::ListDesktopApps { .. }
            | Command::NativeAppIconUrl { .. }
            | Command::GetThreadWorkspaceStatus { .. }
    ) || (matches!(frame, Command::ComputerUsePermissions { .. }) && crate::cua::status::serves())
}

#[inline(never)]
pub(crate) fn handle<'a>(
    host: &'a Host,
    frame: Command,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    handle_for_connection(host, 0, None, frame, false)
}

/// Apply phone workspace authorization on the owner before looking up command receipts.
pub(crate) async fn handle_remote_phone_workspace(host: &Host, frame: Command) -> CommandReply {
    authorize_phone_workspace_change(host, &frame).await?;
    handle_for_connection(host, 0, None, frame, true).await
}

#[inline(never)]
pub(crate) fn handle_for_connection<'a>(
    host: &'a Host,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    frame: Command,
    restrict_workspace: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    if matches!(frame, Command::SlackChannel { .. }) {
        return box_slack_channel_command(host, frame);
    }
    if is_managed_secret_command(&frame) {
        return box_managed_secret_command(host, frame);
    }
    box_handle_merge_back_inner(host, frame, None, conn_id, conn_alive, restrict_workspace)
}

/// `slack_channel` (S4a): Slack settings and the Socket Mode bridge. Its `configure` op carries
/// write-only tokens, so it never enters the dedupe cache or the command log; every op is safe to
/// repeat (settings are written whole, the bridge restart is idempotent).
async fn slack_channel_command(host: &Host, frame: Command) -> CommandReply {
    match frame {
        Command::SlackChannel {
            client_request_id,
            request,
            ..
        } => {
            if client_request_id.is_empty() {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "clientRequestId is empty",
                ));
            }
            crate::channels::slack_runtime::handle_command(host, request).await
        }
        _ => Err(command_error(
            Reason::Internal,
            "not a slack_channel command",
        )),
    }
}

#[inline(never)]
pub(crate) fn handle_merge_back_for<'a>(
    host: &'a Host,
    frame: Command,
    caller_run: Option<CallerRun>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    // The command future is large (every command's state machine plus CommandValue); boxing it keeps
    // it off the caller's stack, so a caller's own future stays small (C5-36: merge_back tests had
    // reached the 2 MiB test-thread stack on Linux debug builds).
    if matches!(frame, Command::SlackChannel { .. }) {
        return box_slack_channel_command(host, frame);
    }
    if is_managed_secret_command(&frame) {
        return box_managed_secret_command(host, frame);
    }
    box_handle_merge_back_inner(host, frame, caller_run, 0, None, false)
}

async fn handle_read_command(host: &Host, key: String, frame: Command) -> CommandReply {
    if let Command::GetMachineNewThreadOptions { machine, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        return crate::mcp::remote_dispatch::ui_new_thread_options(host, machine)
            .await
            .map(|options| CommandValue {
                machine_new_thread_options: Some(options),
                ..CommandValue::default()
            })
            .map_err(|refusal| refusal.error);
    }
    if let Command::ListWorktrees { repo, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        let repo = repo.as_ref().map(|r| std::path::PathBuf::from(r.as_str()));
        return match crate::worktree::inventory::host_list_worktrees(host, repo.as_deref()).await {
            Ok(inventory) => Ok(CommandValue {
                worktree_inventory: Some(Box::new(inventory)),
                ..CommandValue::default()
            }),
            Err(crate::worktree::inventory::InventoryError::InvalidRequest(message)) => {
                Err(command_error(Reason::InvalidRequest, message))
            }
            Err(crate::worktree::inventory::InventoryError::Unavailable(message)) => {
                Err(command_error(Reason::NotAvailable, message))
            }
        };
    }
    if let Command::ListComputerUseApps { thread_id, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        return Box::pin(list_computer_use_apps(host, thread_id.clone())).await;
    }
    if let Command::ListDesktopApps { thread_id, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        return Box::pin(list_desktop_apps(host, thread_id.clone())).await;
    }
    if let Command::NativeAppIconUrl { app, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        return Box::pin(native_app_icon_url(host, app.clone())).await;
    }
    if let Command::GetThreadWorkspaceStatus { thread_id, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        let status = crate::worktree::restore::get_thread_workspace_status(host, thread_id).await;
        return Ok(CommandValue {
            thread_workspace_status: Some(Box::new(status)),
            ..CommandValue::default()
        });
    }
    if matches!(frame, Command::ListDeleteReceipts { .. }) {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        let receipts = host
            .list_active_delete_receipts()
            .await
            .map_err(|refusal| command_error(refusal.code, refusal.message))?;
        return Ok(CommandValue {
            delete_receipts: Some(Box::new(
                receipts.into_iter().map(|r| r.to_wire()).collect(),
            )),
            ..CommandValue::default()
        });
    }
    if matches!(frame, Command::ComputerUsePermissions { .. }) && crate::cua::status::serves() {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        let perms = host.read_computer_use_permissions().await;
        return Ok(CommandValue {
            computer_use_permissions: Some(Box::new(perms)),
            ..CommandValue::default()
        });
    }
    Err(command_error(Reason::InvalidRequest, "not a read command"))
}

/// A start naming this machine's own device id is a local start (kept out of
/// [handle_merge_back_inner]'s frame: its tests run close to the debug stack limit).
async fn local_machine_start(host: &Host, frame: &mut Command) {
    let local = crate::mcp::remote_dispatch::local_device_id(host).await;
    if let Command::StartThread { machine, .. } = frame
        && machine.as_ref().map(|m| m.node_id.as_str()) == local.as_deref()
        && local.is_some()
    {
        *machine = None;
    }
}

/// A remote start in flight answers repeats with an unknown outcome until it settles.
#[inline(never)]
fn reserve_remote_start(host: &Host, key: &str, args: &serde_json::Value) {
    host.inner.dedupe.lock().expect("dedupe").insert_if_absent(
        key.to_owned(),
        DedupeEntry {
            args: Some(args.clone()),
            rebuilt: None,
            reply: Err(command_error(
                Reason::UnknownOutcome,
                "remote launch is in progress",
            )),
            rerun: true,
        },
    );
}

/// A person's send, stop, answer, read mark, delete or archive naming another mesh machine (kept out of
/// [handle_merge_back_inner]'s frame: its tests run close to the debug stack limit).
#[inline(never)]
fn is_remote_control(host: &Host, frame: &Command) -> bool {
    goat2_host_peer::thread_commands::thread_command_machine(frame).is_some_and(|(machine, _)| {
        crate::mcp::remote_dispatch::resolve_target_machine(host, machine).is_some()
    })
}

/// Forwards a person's command to the machine it names (see [is_remote_control]).
async fn forward_thread_command(host: &Host, frame: Command, from_phone: bool) -> CommandReply {
    if frame.client_request_id().is_none_or(str::is_empty) {
        return Err(command_error(
            Reason::InvalidRequest,
            "clientRequestId is empty",
        ));
    }
    remote_control_command(host, frame, from_phone)
        .await
        .map_err(|refusal| refusal.error)
}

async fn remote_control_command(
    host: &Host,
    frame: Command,
    from_phone: bool,
) -> Result<crate::api::CommandValue, Refused> {
    let Some(machine) = goat2_host_peer::thread_commands::thread_command_machine(&frame)
        .map(|(machine, _)| machine.clone())
    else {
        return Err(command_error(Reason::InvalidRequest, "not a remote command").into());
    };
    crate::mcp::remote_dispatch::ui_thread_control(host, &machine, frame, from_phone)
        .await
        .map_err(Refused::passing_error)
}

/// A person's side chat start or fork of a thread on another machine
/// (`ui_thread_control.side_chat_fork/1`): the owner creates it next to the thread and keeps the
/// durable receipt and fork admission, so this host forwards it before its own receipts, fork
/// admission and start bookkeeping (none of which can see the owner's thread). Naming this machine
/// is a local fork. Err(frame): not such a frame, or a local one (the caller goes on with it).
#[inline(never)]
async fn remote_side_chat_fork(
    host: &Host,
    mut frame: Command,
    from_run: bool,
) -> Result<CommandReply, Command> {
    use goat2_host_peer::thread_commands::{ThreadCommandKind, thread_command_machine};
    let Some((machine, ThreadCommandKind::SideChatFork)) = thread_command_machine(&frame) else {
        return Err(frame);
    };
    let local = crate::mcp::remote_dispatch::local_device_id(host).await;
    if local.as_deref() == Some(machine.node_id.as_str()) {
        goat2_host_peer::thread_commands::clear_thread_command_machine(&mut frame);
        return Err(frame);
    }
    if from_run {
        return Ok(Err(command_error(
            Reason::NotAllowed,
            "a run cannot start side chats or forks on another machine",
        )));
    }
    if crate::mcp::remote_dispatch::resolve_target_machine(host, machine).is_none() {
        return Ok(Err(command_error(
            Reason::NotAvailable,
            "That machine is not connected to this one; connect it in Settings and try again",
        )));
    }
    if frame.client_request_id().is_none_or(str::is_empty) {
        return Ok(Err(command_error(
            Reason::InvalidRequest,
            "clientRequestId is empty",
        )));
    }
    Ok(Box::pin(remote_control_command(host, frame, false))
        .await
        .map_err(|refused| refused.error))
}

/// A person's answer to a secret request of a thread on another machine: it goes to that machine
/// only, over the direct peer link (`ui_thread_control.secret_answers/1`), and like a local answer
/// never into this host's dedupe cache, in-flight table, command lock or log (docs/structure/71
/// I-3). The owner runs it through its own secret path. A run never answers for another machine.
#[inline(never)]
async fn remote_secret_answer(host: &Host, frame: Command, from_run: bool) -> CommandReply {
    if from_run {
        return Err(command_error(
            Reason::NotAllowed,
            "a run cannot answer a secret request of another machine",
        ));
    }
    if frame.client_request_id().is_none_or(str::is_empty) {
        return Err(command_error(
            Reason::InvalidRequest,
            "clientRequestId is empty",
        ));
    }
    Box::pin(remote_control_command(host, frame, false))
        .await
        .map_err(|refused| refused.error)
}

// Keep the merge-back admission future out of the common command handler's stack frame.
#[inline(never)]
fn box_merge_back_admission<'a>(
    host: &'a Host,
    frame: Command,
    caller_run: Option<CallerRun>,
    key: String,
    command_label: &'static str,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(async move {
        let guard = host.inner.command_lock.lock(command_label).await;
        let (mut receiver, deduped) = {
            // Lock order: sessions (the shutdown fence) -> REFRESH_ADMISSION -> dedupe ->
            // in_flight. These are synchronous locks and none is held across an await.
            let _sessions = host.inner.sessions.lock().expect("sessions");
            if host.is_shutting_down() {
                return Err(command_error(Reason::NotAvailable, "host is shutting down"));
            }
            let args = dedupe_args(&frame);
            let admission = fork_admission(host, &key, &args, true);
            match admission {
                RefreshAdmission::Reply(reply) => return *reply,
                RefreshAdmission::Wait(receiver) => (receiver, true),
                RefreshAdmission::Run(answered) => {
                    let receiver = answered.subscribe();
                    let owned_host = host.clone();
                    let task = tokio::spawn(async move {
                        let mut finish = FinishInFlight {
                            host: &owned_host,
                            key: &key,
                            answered: Some(answered),
                            persist_unknown_on_drop: false,
                            unknown_on_drop: true,
                        };
                        #[cfg(test)]
                        if !pause_test_merge(&owned_host, &key).await {
                            return;
                        }
                        let executed = merge_back(&owned_host, frame, caller_run).await;
                        let _guard = owned_host.inner.command_lock.lock(command_label).await;
                        // The durable receipt, including its expiry and uncertain states, is the
                        // authority for every completed retry. Keep only the key for conflicts.
                        let preserve = owned_host
                            .inner
                            .dedupe
                            .lock()
                            .expect("dedupe")
                            .contains_key(&key)
                            && executed.as_ref().err().is_some_and(|e| {
                                matches!(
                                    e.error.reason.as_str(),
                                    "idempotency_conflict" | "unknown_outcome"
                                )
                            });
                        let reply = if preserve {
                            executed.map_err(|e| e.error)
                        } else {
                            remember(&owned_host, key.clone(), args, executed, false, true)
                        };
                        finish.answer(reply);
                    });
                    let mut tasks = host.inner.merge_tasks.lock().expect("merge tasks");
                    tasks.retain(|task| !task.is_finished());
                    tasks.push(task);
                    (receiver, false)
                }
            }
        };
        drop(guard);
        let reply = match receiver.wait_for(Option::is_some).await {
            Ok(reply) => reply.clone().expect("checked"),
            Err(_) => Err(command_error(
                Reason::UnknownOutcome,
                "merge-back command stopped",
            )),
        };
        reply.map(|mut value| {
            if deduped {
                value.deduped = Some(true);
            }
            value
        })
    })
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
fn box_handle_merge_back_pre_lock<'a>(
    host: &'a Host,
    frame: Command,
    caller_run: Option<CallerRun>,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> PreLockFuture<'a> {
    Box::pin(handle_merge_back_pre_lock(
        host,
        frame,
        caller_run,
        conn_id,
        conn_alive,
        restrict_workspace,
    ))
}

#[inline(never)]
fn box_handle_merge_back_locked<'a>(
    host: &'a Host,
    passed: Box<PreLockCommand>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>> {
    Box::pin(handle_merge_back_locked(host, passed))
}

async fn handle_merge_back_inner(
    host: &Host,
    frame: Command,
    caller_run: Option<CallerRun>,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> CommandReply {
    match box_handle_merge_back_pre_lock(
        host,
        frame,
        caller_run,
        conn_id,
        conn_alive,
        restrict_workspace,
    )
    .await
    {
        Ok(reply) => *reply,
        Err(passed) => box_handle_merge_back_locked(host, passed).await,
    }
}

/// Pre-lock fast paths and guards split out from [`handle_merge_back_locked`] so commands that
/// never enter the serialized lock path (e.g. `RefreshProviders`, `MergeBack`, reads, secrets)
/// do not pay the locked path's debug stack frame.
async fn handle_merge_back_pre_lock(
    host: &Host,
    mut frame: Command,
    caller_run: Option<CallerRun>,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
) -> PreLockOutcome {
    let command_label = super::command_lock::command_label(&frame);
    if caller_run.is_none()
        && let Err(error) = require_local_thread_for_command(host, &frame)
    {
        let Some(key) = frame.client_request_id() else {
            return Ok(Box::new(Err(command_error(
                Reason::InvalidRequest,
                "not a command frame",
            ))));
        };
        if key.is_empty() {
            return Ok(Box::new(Err(command_error(
                Reason::InvalidRequest,
                "clientRequestId is empty",
            ))));
        }
        if is_reserved_read_command(&frame)
            || matches!(
                frame,
                Command::GitStatus { .. } | Command::ThreadPullRequest { .. }
            )
        {
            if let Err(err) = host.reserve_read(key, args_of(&frame)).await {
                return Ok(Box::new(Err(err)));
            }
        } else {
            let args = dedupe_args(&frame);
            let _guard = host.inner.command_lock.lock(command_label).await;
            let conflict = || {
                command_error(
                    Reason::IdempotencyConflict,
                    "clientRequestId was already used with different arguments",
                )
            };
            if host
                .inner
                .in_flight
                .lock()
                .expect("in flight")
                .get(key)
                .is_some_and(|entry| entry.args != args)
            {
                return Ok(Box::new(Err(conflict())));
            }
            let mut dedupe = host.inner.dedupe.lock().expect("dedupe");
            if let Some(entry) = dedupe.get(key) {
                if !entry.matches(&frame, &args) {
                    return Ok(Box::new(Err(conflict())));
                }
            } else {
                dedupe.insert(
                    key.to_owned(),
                    DedupeEntry {
                        args: Some(args),
                        rebuilt: None,
                        reply: Err(error.clone()),
                        rerun: true,
                    },
                );
            }
        }
        return Ok(Box::new(Err(error)));
    }
    // refresh_providers answers within REFRESH_ANSWER_WITHIN of its arrival.
    let arrived = tokio::time::Instant::now();
    if matches!(
        frame,
        Command::StartThread {
            machine: Some(_),
            ..
        }
    ) {
        box_local_machine_start(host, &mut frame).await;
    }
    // Plan off (HostOptions::plan_mode_enabled): refuse Plan from any client; an explicit default is what every
    // current client sends and stays accepted.
    let plan_requested = match &frame {
        Command::StartThread {
            interaction_mode, ..
        }
        | Command::ChangeThread {
            interaction_mode, ..
        } => interaction_mode
            .as_ref()
            .is_some_and(|mode| !matches!(mode, goat2_contracts::ProviderInteractionMode::Default)),
        _ => false,
    };
    if plan_requested && !host.inner.opts.plan_mode_enabled {
        return Ok(Box::new(Err(command_error(
            Reason::NotAllowed,
            "Plan mode is not enabled",
        ))));
    }
    // A secret answer bypasses DedupeCache, in_flight, and command_lock completely (docs/structure/71
    // I-3): values are never serialized into dedupe args, logged, written to goat.jsonl, or echoed
    // in replies. Per-request serialization happens inside SecretRequests::answer.
    if matches!(frame, Command::AnswerSecretRequest { .. }) && is_remote_control(host, &frame) {
        return Ok(Box::new(
            box_remote_secret_answer(host, frame, caller_run.is_some()).await,
        ));
    }
    frame = match box_remote_side_chat_fork(host, frame, caller_run.is_some()).await {
        Ok(reply) => return Ok(Box::new(reply)),
        Err(frame) => frame,
    };
    // A file of a thread on another machine (H3): that machine mints its URL, this host serves it.
    if let Command::CreateAssetUrl {
        machine: Some(machine),
        ..
    } = &frame
        && crate::mcp::remote_dispatch::resolve_target_machine(host, machine).is_some()
    {
        if caller_run.is_some() {
            return Ok(Box::new(Err(command_error(
                Reason::NotAllowed,
                "a run cannot open files of another machine",
            ))));
        }
        let machine = machine.clone();
        return Ok(Box::new(box_ui_asset_url(host, &machine, frame).await));
    }
    if let Command::AnswerSecretRequest {
        client_request_id,
        thread_id,
        request_id,
        answer,
        ..
    } = frame
    {
        if client_request_id.is_empty() {
            return Ok(Box::new(Err(command_error(
                Reason::InvalidRequest,
                "clientRequestId is empty",
            ))));
        }
        return Ok(Box::new(
            box_answer_secret_request(host, thread_id, request_id, answer).await,
        ));
    }
    let Some(key) = frame.client_request_id().map(str::to_owned) else {
        return Ok(Box::new(Err(command_error(
            Reason::InvalidRequest,
            "not a command frame",
        ))));
    };
    if key.is_empty() {
        return Ok(Box::new(Err(command_error(
            Reason::InvalidRequest,
            "clientRequestId is empty",
        ))));
    }
    if is_reserved_read_command(&frame) {
        return Ok(Box::new(box_handle_read_command(host, key, frame).await));
    }
    // P3-G forge & Git status reads: key reserved with arguments, every identical repeat reads afresh.
    let frame = match crate::forge::ws::take_read_frame(frame) {
        Ok(taken) => {
            if let Err(err) = crate::api::WsHost::reserve_read(host, &key, taken.args()).await {
                return Ok(Box::new(Err(err)));
            }
            return Ok(Box::new(box_forge_execute_read(host, taken.request).await));
        }
        Err(frame) => frame,
    };
    if matches!(frame, Command::MergeBack { .. }) {
        return Ok(Box::new(
            box_merge_back_admission(host, frame, caller_run, key, command_label).await,
        ));
    }
    // refresh_providers has its own path: never the command lock (see refresh_command).
    if matches!(frame, Command::RefreshProviders { .. }) {
        return Ok(Box::new(
            box_refresh_command(host, frame, key, arrived).await,
        ));
    }
    Err(Box::new(PreLockCommand {
        frame,
        caller_run,
        conn_id,
        conn_alive,
        restrict_workspace,
        command_label,
        arrived,
        key,
    }))
}

async fn handle_merge_back_locked(host: &Host, passed: Box<PreLockCommand>) -> CommandReply {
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
    let pr_write = super::command_receipts::is_pr_write(&frame);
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
        let mut finish = FinishInFlight {
            host,
            key: &key,
            answered: Some(answered),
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
        return reply;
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
        return match receiver.wait_for(Option::is_some).await {
            Ok(reply) => reply.clone().expect("checked"),
            Err(_) => Err(command_error(
                Reason::UnknownOutcome,
                "thread command stopped",
            )),
        };
    }
    // A take over is state-free and repeatable (lane P3-V stage 0): the key is reserved with its
    // arguments for conflict checks, but the reply is never replayed, so each call checks the
    // request again (a repeat after it closed says so).
    // create_phone_invite keeps no secret for a replay (lane C P1 on bf038bb): the key is reserved with the fixed
    // invite_already_created refusal BEFORE the invite is made, so a repeat, concurrent or later, gets that refusal
    // and never the QR; only this first call answers the QR. A refusal from making the invite replaces the
    // reservation (passing ones rerun).
    if let (Command::CreatePhoneInvite { .. }, Some(phones)) =
        (&frame, host.inner.phones.get().cloned())
    {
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
        let refused = match phones.create_invite().await {
            Ok(invite) => {
                tracing::info!(invite = %invite.invite_id, "phone invite made for the local UI");
                return Ok(CommandValue {
                    phone_invite: Some(invite),
                    ..CommandValue::default()
                });
            }
            Err(e) => invite_refusal(e),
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
            // Reads Tailscale, Pen (up to 5 s) and probes devices (1.5 s each): never under the command lock.
            | Command::TailnetPeersList { .. }
            // A code join waits on another machine and its person (up to 10 minutes): never under the command lock.
            | Command::CodeJoinStart { .. }
            | Command::CodeJoinFinish { .. }
            | Command::CodeJoinAnswer { .. }
            // Waits minutes on OpenCodex Children (P1-03.1); FleetUpdater runs one sync at a time itself.
            // lan_lease changes the in-memory switch only (docs/design/pen-lan-off.md rule 4 B).
            | Command::LanLease { .. }
            | Command::OpencodexSync { .. }
            | Command::SearchAcpRegistry { .. }
            | Command::PrepareAcpRegistryAgent { .. }
            | Command::RescanGlobalSkills { .. }
            | Command::TerminalOpenTui { .. }
            | Command::WorkspaceWriteFile { .. }
            | Command::GetTurnItem { .. }
            | Command::CreateAssetUrl { .. }
            // Waits up to stop_agents_wait for runs to end: never under the command lock.
            | Command::StopAgents { .. }
            // git, a snapshot and a folder move (P5-W): never under the command lock.
            | Command::RemoveWorktree { .. }
            | Command::RestoreThreadWorkspace { .. }
            | Command::HandoffWorktree { .. }
            | Command::ChangeThreadWorkspace { .. }
            | Command::RevertCheckpoint { .. }
            // Local Git commit/push/create-PR & branch ops (P3-G): serialized per-repo, never under the command lock.
            | Command::GitRunAction { .. }
            | Command::GitPull { .. }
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
            | Command::PullRequestSetAssignees { .. }
            | Command::GitCreateBranch { .. }
            | Command::GitCheckoutBranch { .. }
            | Command::GitPreparePullRequestThread { .. }
            | Command::GitInit { .. }
            | Command::PublishRepository { .. }
            | Command::GitDeleteBranch { .. }
            | Command::LinkThreadPullRequest { .. }
            | Command::UnlinkThreadPullRequest { .. }
            | Command::WatchThreadPullRequest { .. }
            | Command::RunStorageCleanup { .. }
            | Command::RespondWorktreeCleanupPreview { .. }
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
    // Answered even when this caller goes away mid-run, so a waiting repeat never hangs.
    let mut finish = FinishInFlight {
        host,
        key: &key,
        answered,
        persist_unknown_on_drop: matches!(
            &frame,
            Command::PullRequestRunAction { .. }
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
                | Command::PullRequestSetAssignees { .. }
        ),
        unknown_on_drop: remote_control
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
                    | Command::PullRequestSetAssignees { .. }
                    | Command::GitPull { .. }
                    | Command::GitCreateBranch { .. }
                    | Command::GitCheckoutBranch { .. }
                    | Command::GitPreparePullRequestThread { .. }
                    | Command::GitInit { .. }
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
    let pathless_cache = matches!(frame, Command::WorkspaceWriteFile { .. });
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
            // A lease renewal is a fresh lease each time (rule 4 B), never a replay.
            | Command::LanLease { .. }
    );
    // MCP thread.send_attachments: the person's send_input arm, with the calling run checked by the
    // thread's actor when it admits the input (see [send_with_attachments]).
    #[cfg(test)]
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
                    super::command_receipts::finish_client_settings(&keys, &key, &args, reply_ref)
                        .await
                } else if pull_receipt {
                    super::command_receipts::finish_git_pull(&keys, &key, &args, reply_ref).await
                } else {
                    super::command_receipts::finish_checkout(&keys, &key, &args, reply_ref).await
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
                    super::command_receipts::finish_pr_write(&keys, &key, &args, reply_ref).await
                }
                Err(_) => Err(()),
            }
        } else {
            box_record_command_receipt(host, &key, &args, reply_ref, receipt_best_effort).await
        };
        if recorded.is_err() {
            Err(command_error(
                Reason::UnknownOutcome,
                if pr_write {
                    "The change may have been applied. Check the pull request before trying again."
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
}

/// Delivers a person's answer to a pending `RequestKind::Secret` through the host-owned
/// `SecretRequests` service (Blocker S6, docs/structure/71 I-3). Never caches in `DedupeCache`, never
/// logs the answer value, and never quotes the value in `CommandValue` or `CommandError`.
async fn answer_secret_request(
    host: &Host,
    thread_id: ThreadId,
    request_id: goat2_contracts::RequestId,
    answer: goat2_contracts::SecretRequestAnswer,
) -> CommandReply {
    if host.is_shutting_down() {
        return Err(command_error(Reason::NotAvailable, "host is shutting down"));
    }
    if host
        .inner
        .runtime
        .lock()
        .expect("runtime")
        .get(&thread_id)
        .is_some_and(|rt| rt.fenced.is_some())
    {
        return Err(command_error(
            Reason::RestartRequired,
            "the thread log failed to write; restart the host before answering",
        ));
    }
    let Some(secrets) = host.secret_requests().cloned() else {
        return Err(command_error(
            Reason::NotAvailable,
            "secret store is not available on this host",
        ));
    };
    let _in_flight = host.begin_secret_answer(&thread_id, &request_id);
    secrets
        .answer(goat2_contracts::SecretRequestAnswerInput {
            thread_id,
            request_id,
            answer,
        })
        .await
        .map(|()| CommandValue::default())
        .map_err(super::secret_ledger::secret_request_command_error)
}

fn vault_command_error(err: crate::secrets::VaultError) -> CommandError {
    use crate::secrets::VaultError;
    use goat2_contracts::AgentSurfaceErrorCode;
    let (code, reason) = match err {
        VaultError::InvalidName => (AgentSurfaceErrorCode::InvalidRequest, "invalid_name"),
        VaultError::InvalidDomain
        | VaultError::InvalidDescription
        | VaultError::EmptyValue
        | VaultError::ValueTooLarge
        | VaultError::InvalidId => (AgentSurfaceErrorCode::InvalidRequest, "invalid_request"),
        VaultError::AlreadyExists => (AgentSurfaceErrorCode::Conflict, "already_exists"),
        VaultError::NotFound => (AgentSurfaceErrorCode::NotFound, "secret_not_found"),
        VaultError::CapacityReached => (
            AgentSurfaceErrorCode::ResourceExhausted,
            "resource_exhausted",
        ),
        VaultError::Unavailable => (AgentSurfaceErrorCode::Unavailable, "not_available"),
        VaultError::Storage => (AgentSurfaceErrorCode::Internal, "internal"),
    };
    CommandError {
        code,
        reason: reason.to_owned(),
        message: err.to_string(),
        retryable: false,
        details: None,
    }
}

async fn run_vault_op<T, F>(host: &Host, op: F) -> Result<T, CommandError>
where
    T: Send + 'static,
    F: FnOnce(crate::secrets::ManagedSecretsVault) -> Result<T, crate::secrets::VaultError>
        + Send
        + 'static,
{
    if host.is_shutting_down() {
        return Err(command_error(Reason::NotAvailable, "host is shutting down"));
    }
    let dir = host.options().data_dir.join("secrets");
    let clock = host.inner.secret_clock.clone();
    tokio::task::spawn_blocking(move || {
        let vault = crate::secrets::ManagedSecretsVault::open(dir, clock)?;
        op(vault)
    })
    .await
    .map_err(|_| command_error(Reason::Internal, "secrets vault task failed"))?
    .map_err(vault_command_error)
}

async fn handle_managed_secret_command(host: &Host, frame: Command) -> CommandReply {
    match frame {
        Command::ListSecrets {
            client_request_id, ..
        } => {
            if client_request_id.is_empty() {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "clientRequestId is empty",
                ));
            }
            list_managed_secrets(host).await
        }
        Command::CreateSecret {
            client_request_id,
            name,
            scope,
            domain,
            description,
            value,
            ..
        } => {
            if client_request_id.is_empty() {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "clientRequestId is empty",
                ));
            }
            create_managed_secret(
                host,
                crate::secrets::CreateManagedSecretInput {
                    name,
                    scope,
                    domain,
                    description,
                    value,
                },
            )
            .await
        }
        Command::RotateSecret {
            client_request_id,
            id,
            value,
            ..
        } => {
            if client_request_id.is_empty() {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "clientRequestId is empty",
                ));
            }
            rotate_managed_secret(host, id, value).await
        }
        Command::RevokeSecret {
            client_request_id,
            id,
            ..
        } => {
            if client_request_id.is_empty() {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "clientRequestId is empty",
                ));
            }
            revoke_managed_secret(host, id).await
        }
        _ => Err(command_error(
            Reason::InvalidRequest,
            "not a secret command",
        )),
    }
}

async fn list_managed_secrets(host: &Host) -> CommandReply {
    let secrets = run_vault_op(host, |vault| vault.list()).await?;
    Ok(CommandValue {
        secrets: Some(Box::new(secrets)),
        ..CommandValue::default()
    })
}

async fn create_managed_secret(
    host: &Host,
    input: crate::secrets::CreateManagedSecretInput,
) -> CommandReply {
    let entry = run_vault_op(host, move |vault| vault.create(input)).await?;
    Ok(CommandValue {
        secret: Some(Box::new(entry)),
        ..CommandValue::default()
    })
}

async fn rotate_managed_secret(
    host: &Host,
    id: String,
    value: goat2_contracts::SecretPlaintext,
) -> CommandReply {
    let entry = run_vault_op(host, move |vault| vault.rotate(&id, value)).await?;
    Ok(CommandValue {
        secret: Some(Box::new(entry)),
        ..CommandValue::default()
    })
}

async fn revoke_managed_secret(host: &Host, id: String) -> CommandReply {
    let revoked = run_vault_op(host, move |vault| vault.revoke(&id)).await?;
    Ok(CommandValue {
        revoked_secret_id: Some(Box::new(revoked)),
        ..CommandValue::default()
    })
}

/// A file save's reply without its path, for the dedupe cache.
#[allow(clippy::result_large_err)]
fn without_saved_path(reply: &CommandReply) -> CommandReply {
    reply.clone().map(|mut value| {
        if let Some(written) = value.workspace_file_written.as_mut() {
            written.relative_path.clear();
        }
        value
    })
}

/// A cached file save's reply with its path rebuilt from the retry's arguments (the same arguments,
/// so the same path); any other reply unchanged.
#[allow(clippy::result_large_err)]
fn with_saved_path(reply: CommandReply, frame: &Command) -> CommandReply {
    let Command::WorkspaceWriteFile { relative_path, .. } = frame else {
        return reply;
    };
    reply.map(|mut value| {
        if let Some(written) = value.workspace_file_written.as_mut()
            && written.relative_path.is_empty()
        {
            written.relative_path = crate::files::file_io::relative_display(relative_path);
        }
        value
    })
}

/// Serializes refresh and fork dedupe checks with in-flight registration. Fork takes the command
/// lock first; refresh never takes it. Both take dedupe before in_flight under this mutex.
static REFRESH_ADMISSION: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct DetachedStart {
    key: String,
    args: Value,
    frame: Command,
    arrived: tokio::time::Instant,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    answered: tokio::sync::watch::Sender<Option<CommandReply>>,
}

fn spawn_detached_start(host: &Host, start: DetachedStart) {
    let owned_host = host.clone();
    let task = tokio::spawn(async move {
        let DetachedStart {
            key,
            args,
            frame,
            arrived,
            conn_id,
            conn_alive,
            answered,
        } = start;
        let mut finish = FinishInFlight {
            host: &owned_host,
            key: &key,
            answered: Some(answered),
            persist_unknown_on_drop: false,
            unknown_on_drop: true,
        };
        #[cfg(test)]
        if !pause_test_start(&owned_host, &key).await {
            return;
        }
        warm_plan_probe(&owned_host, &frame).await;
        let remote = matches!(
            frame,
            Command::StartThread {
                machine: Some(_),
                ..
            }
        );
        let guard = if remote {
            None
        } else {
            Some(owned_host.inner.command_lock.lock("StartThread").await)
        };
        let executed = execute(
            &owned_host,
            frame,
            arrived,
            conn_id,
            conn_alive.as_ref(),
            false,
        )
        .await;
        let _guard = match guard {
            Some(guard) => guard,
            None => owned_host.inner.command_lock.lock("StartThread").await,
        };
        let reply = remember(&owned_host, key.clone(), args, executed, false, false);
        finish.answer(reply);
    });
    let mut tasks = host.inner.merge_tasks.lock().expect("merge tasks");
    tasks.retain(|task| !task.is_finished());
    tasks.push(task);
}

async fn warm_plan_probe(host: &Host, frame: &Command) {
    if !host.inner.opts.plan_mode_enabled {
        return;
    }
    let provider = match frame {
        Command::SendInput { thread_id, .. } if host.is_thread_in_plan_mode(thread_id) => host
            .inner
            .store
            .card(thread_id)
            .map(|card| card.engine.provider_instance_id),
        Command::StartThread {
            machine: None,
            interaction_mode,
            model_selection,
            parent,
            side_chat_of,
            ..
        } if matches!(
            interaction_mode,
            Some(goat2_contracts::ProviderInteractionMode::Plan)
        ) || parent
            .as_ref()
            .is_some_and(|id| host.is_thread_in_plan_mode(id)) =>
        {
            model_selection
                .as_ref()
                .map(|s| s.instance_id.clone())
                .or_else(|| {
                    side_chat_of
                        .as_ref()
                        .and_then(|id| host.inner.store.card(id))
                        .map(|card| card.engine.provider_instance_id)
                })
        }
        Command::ChangeThread {
            thread_id,
            interaction_mode,
            model_selection,
            ..
        } if matches!(
            interaction_mode,
            Some(goat2_contracts::ProviderInteractionMode::Plan)
        ) || (interaction_mode.is_none()
            && model_selection.is_some()
            && host.is_thread_in_plan_mode(thread_id)) =>
        {
            model_selection
                .as_ref()
                .map(|s| s.instance_id.clone())
                .or_else(|| {
                    host.inner
                        .store
                        .card(thread_id)
                        .map(|card| card.engine.provider_instance_id)
                })
        }
        _ => None,
    };
    if let Some(id) = provider {
        let _ = host
            .inner
            .providers
            .instance_plan_mode(host, &id, true)
            .await;
    }
}

/// Probe every live thread's folder once, a few at a time, bounded and off the workers (fs_gate),
/// before checks that resolve them again where they must not wait: a folder that does not answer
/// is then known to the gate and answers at once there. Gives up after twice the probe bound.
async fn warm_thread_folders(host: &Host) {
    const AT_ONCE: usize = 8;
    let mut folders: Vec<String> = host
        .inner
        .store
        .cards()
        .iter()
        .map(|card| card.resolved_cwd().to_owned())
        .filter(|folder| !folder.trim().is_empty())
        .collect();
    folders.sort();
    folders.dedup();
    let mut pending = folders.into_iter();
    let mut running = tokio::task::JoinSet::new();
    let deadline = tokio::time::Instant::now() + 2 * goat2_host_worktree::fs_gate::PROBE_TIMEOUT;
    loop {
        while running.len() < AT_ONCE
            && let Some(folder) = pending.next()
        {
            running.spawn(async move {
                let _ = canonical_bounded(std::path::Path::new(&folder)).await;
            });
        }
        match tokio::time::timeout_at(deadline, running.join_next()).await {
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break,
        }
    }
}

#[cfg(test)]
pub(crate) static MEMORY_TEST_PAUSE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, MergeTestPause>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(test)]
pub(super) async fn pause_test_memory(key: &str) {
    let pause = MEMORY_TEST_PAUSE.lock().unwrap().remove(key);
    if let Some(pause) = pause {
        let _ = pause.entered.send(());
        let _ = tokio::time::timeout(std::time::Duration::from_secs(20), pause.release).await;
    }
}

#[cfg(test)]
static START_TEST_PAUSE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, MergeTestPause>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(test)]
async fn pause_test_start(host: &Host, key: &str) -> bool {
    let pause = START_TEST_PAUSE.lock().unwrap().remove(key);
    if let Some(pause) = pause {
        let shutdown = host.inner.merge_shutdown.notified();
        tokio::pin!(shutdown);
        shutdown.as_mut().enable();
        let _ = pause.entered.send(());
        if host.is_shutting_down() {
            return false;
        }
        tokio::select! { _ = pause.release => {}, _ = shutdown => return false }
    }
    true
}

#[cfg(test)]
static MERGE_TEST_PAUSE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, MergeTestPause>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(test)]
static MERGE_TEST_ADMIT_PAUSE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, MergeTestPause>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(test)]
static MERGE_TEST_FAIL_SETTLEMENT: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<String>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashSet::new()));

#[cfg(test)]
pub(crate) struct MergeTestPause {
    pub(crate) entered: tokio::sync::oneshot::Sender<()>,
    pub(crate) release: tokio::sync::oneshot::Receiver<()>,
}

#[cfg(test)]
async fn pause_test_merge(host: &Host, key: &str) -> bool {
    let pause = {
        let mut slot = MERGE_TEST_PAUSE.lock().unwrap();
        slot.remove(key)
    };
    if let Some(pause) = pause {
        let shutdown = host.inner.merge_shutdown.notified();
        tokio::pin!(shutdown);
        shutdown.as_mut().enable();
        let _ = pause.entered.send(());
        if host.is_shutting_down() {
            return false;
        }
        tokio::select! {
            _ = pause.release => {},
            _ = shutdown => return false,
        }
    }
    true
}

enum RefreshAdmission {
    Reply(Box<CommandReply>),
    Wait(tokio::sync::watch::Receiver<Option<CommandReply>>),
    Run(tokio::sync::watch::Sender<Option<CommandReply>>),
}

fn fork_admission(host: &Host, key: &str, args: &Value, merge: bool) -> RefreshAdmission {
    let _admit = REFRESH_ADMISSION.lock().unwrap_or_else(|e| e.into_inner());
    let cached = host.inner.dedupe.lock().expect("dedupe").get(key);
    let mut in_flight = host.inner.in_flight.lock().expect("in flight");
    let conflict = || {
        RefreshAdmission::Reply(Box::new(Err(command_error(
            Reason::IdempotencyConflict,
            "clientRequestId was already used with different arguments",
        ))))
    };
    match (cached, in_flight.get(key)) {
        (_, Some(running)) if merge && &running.args != args => conflict(),
        (_, Some(running)) if merge => RefreshAdmission::Wait(running.reply.clone()),
        (Some(entry), _)
            if merge
                && entry.args.as_ref().is_some_and(|saved| {
                    saved.get("type").and_then(Value::as_str) == Some("merge_back")
                }) =>
        {
            let (answered, reply) = tokio::sync::watch::channel(None);
            in_flight.insert(
                key.to_owned(),
                InFlight {
                    args: args.clone(),
                    reply,
                },
            );
            RefreshAdmission::Run(answered)
        }
        (Some(entry), _) if entry.args.as_ref().is_none_or(|saved| saved != args) => conflict(),
        (Some(entry), _) if !entry.rerun => {
            RefreshAdmission::Reply(Box::new(entry.reply.map(|mut value| {
                value.deduped = Some(true);
                value
            })))
        }
        (_, Some(running)) if &running.args != args => conflict(),
        (_, Some(running)) => RefreshAdmission::Wait(running.reply.clone()),
        _ => {
            let (answered, reply) = tokio::sync::watch::channel(None);
            in_flight.insert(
                key.to_owned(),
                InFlight {
                    args: args.clone(),
                    reply,
                },
            );
            RefreshAdmission::Run(answered)
        }
    }
}

/// refresh_providers with the dedupe rules but never the command lock: a command holding that
/// lock while it awaits an actor must not push the refresh past its answer bound (item 3 reviews
/// r3 P1, r5-r7; lane E decision). Its cache and in-flight entries use their own mutexes, so
/// repeats and conflicts work as for any command; a locked command racing a refresh with the
/// same clientRequestId can both run (accepted: a refresh is idempotent), except for forks,
/// whose admission also uses REFRESH_ADMISSION.
#[allow(clippy::result_large_err)]
async fn refresh_command(
    host: &Host,
    frame: Command,
    key: String,
    arrived: tokio::time::Instant,
) -> CommandReply {
    let args = dedupe_args(&frame);
    let conflict = || {
        Err(command_error(
            Reason::IdempotencyConflict,
            "clientRequestId was already used with different arguments",
        ))
    };
    let admission = {
        let _admit = REFRESH_ADMISSION.lock().unwrap_or_else(|e| e.into_inner());
        let cached = host.inner.dedupe.lock().expect("dedupe").get(&key);
        let mut in_flight = host.inner.in_flight.lock().expect("in flight");
        match (cached, in_flight.get(&key)) {
            (Some(entry), _) if !entry.matches(&frame, &args) => {
                RefreshAdmission::Reply(Box::new(conflict()))
            }
            (Some(entry), _) if !entry.rerun => {
                RefreshAdmission::Reply(Box::new(entry.reply.map(|mut v| {
                    v.deduped = Some(true);
                    v
                })))
            }
            (_, Some(running)) if running.args != args => {
                RefreshAdmission::Reply(Box::new(conflict()))
            }
            (_, Some(running)) => RefreshAdmission::Wait(running.reply.clone()),
            _ => {
                let (answered, reply) = tokio::sync::watch::channel(None);
                in_flight.insert(
                    key.clone(),
                    InFlight {
                        args: args.clone(),
                        reply,
                    },
                );
                RefreshAdmission::Run(answered)
            }
        }
    };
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
            return reply.map(|mut v| {
                v.deduped = Some(true);
                v
            });
        }
        RefreshAdmission::Run(answered) => answered,
    };
    let mut finish = FinishInFlight {
        host,
        key: &key,
        answered: Some(answered),
        persist_unknown_on_drop: false,
        unknown_on_drop: false,
    };
    let executed = execute(host, frame, arrived, 0, None, false).await;
    let reply = remember(host, key.clone(), args, executed, false, false);
    finish.answer(reply.clone());
    reply
}

/// Ends an in-flight entry: with the reply, or (dropped unanswered) with an error for waiters.
struct FinishInFlight<'a> {
    host: &'a Host,
    key: &'a str,
    answered: Option<tokio::sync::watch::Sender<Option<CommandReply>>>,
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
            let mut error = command_error(
                Reason::UnknownOutcome,
                "The change may have been applied. Check the pull request before trying again.",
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

async fn send_input(host: &Host, thread_id: &ThreadId, input: NewInput) -> Executed {
    if input.text.len() > BLOB_THRESHOLD_BYTES {
        return Err(command_error(Reason::PayloadTooLarge, "message is larger than 64 KB").into());
    }
    let trace = crate::send_trace::current();
    let InputAck { input_id, run_id } = ask(host, thread_id, |tx| match trace {
        Some(trace) => Msg::TracedInput(input, tx, trace),
        None => Msg::Input(input, tx),
    })
    .await?;
    Ok(CommandValue {
        thread_id: Some(thread_id.clone()),
        input_id: Some(input_id),
        run_id,
        ..Default::default()
    })
}

/// send_input's attachments and input, shared by a person's send_input and MCP
/// `thread.send_attachments`. C5-36: every attachment is a finished upload of this thread, sent as
/// the host recorded it, and is recorded as sent before the input line is written, so the upload
/// sweep never removes a blob a log line names. With `caller_run` (an agent run sending to its own
/// thread) the input is the system's, and the thread's actor admits it only while that run is
/// still its running run: the MCP caller cannot hold its run fence across this send, because that
/// actor takes the fence to end the run (MB-FENCE).
#[allow(clippy::too_many_arguments)]
async fn send_with_attachments(
    host: &Host,
    thread_id: ThreadId,
    text: String,
    mode: goat2_contracts::InputMode,
    attachments: Vec<ChatAttachment>,
    context_records: Vec<goat2_contracts::ComposerContextRecord>,
    client_request_id: String,
    caller_run: Option<CallerRun>,
    model_override: Option<Box<goat2_contracts::ReplyModelOverride>>,
) -> Executed {
    // Validate structured composer context records before persisting, binding, or enqueueing.
    if let Err(msg) = goat2_contracts::validate_composer_context_records(&context_records) {
        return Err(command_error(Reason::InvalidRequest, msg).into());
    }
    // Before anything is marked sent: refuse writes onto an archived bot's session thread.
    if crate::bot::registry::bot_of_thread(host, &thread_id)
        .is_some_and(|b| b.archived_at.is_some())
    {
        return Err(command_error(
            Reason::NotAllowed,
            "this bot is archived; restore it before sending messages",
        )
        .into());
    }
    // Before anything is marked sent: refuse sends to a ready/legacy worktree thread whose folder
    // is missing or unreadable on disk instead of accepting a turn that fails mid-flight with
    // "cwd unavailable". Preparing and Failed workspaces keep their setup/retry paths.
    if let Some(card) = host.inner.store.card(&thread_id)
        && card.workspace.as_ref().is_some_and(|w| {
            matches!(
                w.preparation,
                None | Some(goat2_contracts::WorktreePreparation::Ready)
            )
        })
        && let Err(err) = crate::worktree::wiring::resolve_thread_cwd(&card).await
    {
        match err {
            crate::worktree::wiring::WorktreeCwdError::WorktreePreparing => {}
            crate::worktree::wiring::WorktreeCwdError::NotResponding(err) => {
                return Err(Refused::passing_error(
                    goat2_host_ports::ws::remote_panel::validate::fs_gate_error(err),
                ));
            }
            crate::worktree::wiring::WorktreeCwdError::WorktreeMissing { .. }
            | crate::worktree::wiring::WorktreeCwdError::WorktreeUnreadable { .. } => {
                return Err(Refused::passing_error(CommandError {
                    code: goat2_contracts::AgentSurfaceErrorCode::Unavailable,
                    reason: "worktree_missing".to_owned(),
                    message: err.to_string(),
                    retryable: false,
                    details: None,
                }));
            }
        }
    }
    // Before anything is marked sent: a run that already ended, was stopped, fenced or belongs to
    // an earlier engine process writes nothing (the actor's check below is the one that holds;
    // this one keeps such a run from marking uploads sent at all). The same published-runtime
    // test as the actor's check for a caller on another thread (CallerRun::published_live).
    if let Some(caller) = &caller_run
        && !caller.published_live(host.runtime_of(&caller.thread_id).as_ref())
    {
        return Err(Refused::passing(
            Reason::NoActiveRun,
            "the calling run is no longer active, so nothing was written",
        ));
    }
    // send_input's own size check, before anything is marked sent.
    if text.len() > BLOB_THRESHOLD_BYTES {
        return Err(command_error(Reason::PayloadTooLarge, "message is larger than 64 KB").into());
    }
    let mut attachments = attachments;
    let mut bound = (Vec::new(), 0);
    let mut marked = (Vec::new(), 0);
    if let Some(refused) = resolve_attachments_in_place(
        host,
        &thread_id,
        &mut attachments,
        &mut bound,
        &mut marked,
        &client_request_id,
    ) {
        return Err(*refused);
    }
    let key = (!bound.0.is_empty()).then(|| client_request_id.clone());
    let mark_key = (!marked.0.is_empty()).then(|| client_request_id.clone());
    let (from, created_by, sender_thread_id, creation_source) = match &caller_run {
        Some(cr) => (
            InputSource::System,
            Some(goat2_contracts::Actor::Agent),
            Some(cr.thread_id.clone()),
            Some(goat2_contracts::CreationSource::Mcp),
        ),
        None => (InputSource::User, None, None, None),
    };
    let reply = send_input(
        host,
        &thread_id,
        NewInput {
            caller_run,
            from,
            created_by,
            sender_thread_id,
            creation_source,
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            text,
            attachments,
            context_records,
            mode: Some(mode),
            client_request_id,
            model_override,
        },
    )
    .await;
    // Drafts this input bound are settled with it (C5-36 review r1 P1 on f4a969b03e).
    if let Some(key) = key {
        settle_binding(host, &thread_id, &bound, &key, reply.is_ok());
    }
    // Own uploads this call marked sent are pending again when the input was refused before its
    // line was written: only a passing refusal proves that ([Refused::passing]; the caller check,
    // the terminal UI hold). Any other refusal (unknown outcome, a failed or fenced write) keeps
    // them marked, as does a mark another input shares (AttachmentUploads::undo_sent).
    if let (Some(key), Err(refused)) = (mark_key, &reply)
        && refused.passing
    {
        host.inner
            .uploads
            .undo_sent(&thread_id, &marked.0, &key, marked.1);
    }
    reply
}

/// Why an agent's send with attachments (lane AT, docs/design/agent-attachments.md) did not go out.
pub(crate) enum AgentSendError {
    /// The attachments did not resolve to this host's uploads of the thread: nothing was marked.
    Resolve(CommandError),
    /// The thread refused the input.
    Refused(Refusal),
}

/// An agent's input with attachments it uploaded into `thread_id`: resolved and marked for the
/// input `key` (its clientRequestId) exactly as [send_with_attachments] does for a person, then
/// `send` with the host's records of them. A passing refusal unmarks them; drafts the input bound
/// are settled with its outcome, through the log when it was refused.
pub(crate) async fn send_with_agent_attachments<F, Fut>(
    host: &Host,
    thread_id: &ThreadId,
    attachments: Vec<ChatAttachment>,
    key: &str,
    send: F,
) -> Result<InputAck, AgentSendError>
where
    F: FnOnce(Vec<ChatAttachment>) -> Fut,
    Fut: std::future::Future<Output = Result<InputAck, Refusal>>,
{
    let mut attachments = attachments;
    let mut bound = (Vec::new(), 0);
    let mut marked = (Vec::new(), 0);
    if let Some(refused) = resolve_attachments_in_place(
        host,
        thread_id,
        &mut attachments,
        &mut bound,
        &mut marked,
        key,
    ) {
        return Err(AgentSendError::Resolve(refused.error));
    }
    let reply = send(attachments).await;
    settle_binding(host, thread_id, &bound, key, reply.is_ok());
    if let Err(refusal) = &reply
        && refusal.passing
        && !marked.0.is_empty()
    {
        host.inner
            .uploads
            .undo_sent(thread_id, &marked.0, key, marked.1);
    }
    reply.map_err(AgentSendError::Refused)
}

/// A send_input frame from an agent run to its own thread ([send_with_attachments]). Its own frame,
/// boxed by the caller, as the execute parts are.
#[inline(never)]
async fn execute_send_for(host: &Host, frame: Command, caller_run: CallerRun) -> Executed {
    let Command::SendInput {
        client_request_id,
        thread_id,
        text,
        mode,
        attachments,
        workspace_strategy,
        context_records,
        model_override,
        ..
    } = frame
    else {
        unreachable!("only send_input reaches here")
    };
    if model_override.is_some() {
        return Err(command_error(
            Reason::NotAvailable,
            "an agent run cannot override the model of a reply",
        )
        .into());
    }
    if workspace_strategy.is_some() || thread_id != caller_run.thread_id {
        return Err(command_error(
            Reason::NotAvailable,
            "an agent sends attachments only to its own thread",
        )
        .into());
    }
    send_with_attachments(
        host,
        thread_id,
        text,
        mode,
        attachments.unwrap_or_default(),
        context_records.unwrap_or_default(),
        client_request_id,
        Some(caller_run),
        None,
    )
    .await
}

fn merge_rejection(code: crate::mcp::key_domains::merge_back::Rejection) -> CommandError {
    use crate::mcp::key_domains::merge_back::Rejection;
    let (reason, message) = match code {
        Rejection::InvalidSource => (Reason::ThreadNotFound, "merge source not found"),
        Rejection::InvalidTarget => (Reason::ThreadNotFound, "merge target not found"),
        Rejection::InvalidLineage => (
            Reason::NotAllowed,
            "merge source lineage does not match target",
        ),
        Rejection::InvalidRun => (Reason::StaleRun, "merge source run is stale"),
        Rejection::RunNotFound => (Reason::RunNotFound, "merge source run not found"),
        Rejection::ArchivedTarget => (Reason::NotAllowed, "merge target is archived"),
        Rejection::AdmissionRefused => (Reason::NotAllowed, "merge admission refused"),
    };
    command_error(reason, message)
}

async fn merge_back(host: &Host, frame: Command, caller_run: Option<CallerRun>) -> Executed {
    use crate::core::fork::{merge, merge_receipt as receipt, source};
    use crate::mcp::key_domains::merge_back::{self as domain, Rejection};
    use goat2_contracts::{InputId, InputKind, InputMode, MergeBackSource};
    enum PreparationError {
        Existing(Option<Rejection>),
        Refusal(Box<CommandError>),
    }
    impl From<Option<Rejection>> for PreparationError {
        fn from(value: Option<Rejection>) -> Self {
            Self::Existing(value)
        }
    }
    let Command::MergeBack {
        client_request_id,
        thread_id,
        target_thread_id,
        run_id,
        ..
    } = frame
    else {
        unreachable!()
    };
    let unknown = || command_error(Reason::UnknownOutcome, "merge-back outcome is unknown");
    let key_host = host.clone();
    let keys = tokio::task::spawn_blocking(move || key_host.keys())
        .await
        .map_err(|_| Refused::from(unknown()))?;
    receipt::reconcile_retry(
        &keys,
        host.inner.store.clone(),
        client_request_id.clone(),
        thread_id.to_string(),
        target_thread_id.to_string(),
        run_id.as_ref().map(ToString::to_string),
        crate::thread_actions::now_ms(),
    )
    .await
    .map_err(|_| Refused::from(unknown()))?;
    let reserved = match receipt::reserve(
        &keys,
        client_request_id.clone(),
        thread_id.to_string(),
        target_thread_id.to_string(),
        run_id.as_ref().map(ToString::to_string),
        crate::thread_actions::now_ms(),
    )
    .await
    {
        Ok(receipt::ReserveResult::Fresh(row)) => row,
        Ok(receipt::ReserveResult::Conflict) => {
            return Err(command_error(
                Reason::IdempotencyConflict,
                "clientRequestId was already used with different arguments",
            )
            .into());
        }
        Ok(receipt::ReserveResult::Unknown) | Err(_) => return Err(unknown().into()),
        Ok(receipt::ReserveResult::Replay(receipt::Replay::Rejected { code })) => {
            return Err(merge_rejection(code).into());
        }
        Ok(receipt::ReserveResult::Replay(receipt::Replay::Accepted {
            target_id,
            input_id,
        })) => {
            return Ok(CommandValue {
                thread_id: Some(ThreadId::new(target_id)),
                input_id: Some(InputId::new(input_id)),
                deduped: Some(true),
                ..Default::default()
            });
        }
    };
    let store = host.inner.store.clone();
    let src = thread_id.clone();
    let dst = target_thread_id.clone();
    let run = run_id.clone();
    let prepared = tokio::task::spawn_blocking(move || {
        let source_card = store
            .card_checked(&src)
            .map_err(|_| None)?
            .ok_or(Some(Rejection::InvalidSource))?;
        let target_card = store
            .card_checked(&dst)
            .map_err(|_| None)?
            .ok_or(Some(Rejection::InvalidTarget))?;
        if target_card.archived_at.is_some() {
            return Err(Some(Rejection::ArchivedTarget).into());
        }
        merge::validate_lineage(&source_card, &target_card)
            .map_err(|_| Some(Rejection::InvalidLineage))?;
        let source_before = store.recovery_boundary(&src).map_err(|_| None)?;
        if source_before.epoch != source_card.epoch {
            return Err(None.into());
        }
        let lines = source::read_source_lines(store.as_ref(), &src).map_err(|_| None)?;
        let source_after = store.recovery_boundary(&src).map_err(|_| None)?;
        if source_after.epoch != source_before.epoch || source_after.seq < source_before.seq {
            return Err(None.into());
        }
        let (selected, summary) = merge::prepare(
            store.as_ref(),
            &source_card,
            &target_card,
            &lines,
            run.as_ref(),
        )
        .map_err(|err| {
            if err.reason == "run_not_found" {
                PreparationError::Existing(Some(Rejection::RunNotFound))
            } else if matches!(err.reason.as_str(), "stale_run" | "not_available") {
                PreparationError::Existing(Some(Rejection::InvalidRun))
            } else if matches!(
                err.code,
                goat2_contracts::AgentSurfaceErrorCode::PermissionDenied
                    | goat2_contracts::AgentSurfaceErrorCode::FailedPrecondition
                    | goat2_contracts::AgentSurfaceErrorCode::NotFound
                    | goat2_contracts::AgentSurfaceErrorCode::InvalidRequest
            ) {
                PreparationError::Refusal(err)
            } else {
                PreparationError::Existing(None)
            }
        })?;
        let selected = MergeBackSource {
            thread_id: selected.thread_id,
            epoch: selected.epoch.ok_or(None)?,
            seq: selected.seq,
            run_id: selected.run_id,
        };
        let cursor = store.recovery_boundary(&dst).map_err(|_| None)?;
        let boundary = merge::admission_boundary(&target_card, &cursor).map_err(|_| None)?;
        Ok::<_, PreparationError>((selected, summary, cursor, boundary))
    })
    .await;
    let (selected, summary, cursor, boundary) = match prepared {
        Ok(Ok(value)) => value,
        Ok(Err(PreparationError::Existing(Some(code)))) => {
            let error = merge_rejection(code.clone());
            if receipt::reject_reserved(&keys, reserved, code, crate::thread_actions::now_ms())
                .await
                .is_err()
            {
                return Err(unknown().into());
            }
            return Err(error.into());
        }
        Ok(Err(PreparationError::Refusal(error))) => {
            if receipt::release(&keys, reserved).await.is_err() {
                return Err(unknown().into());
            }
            return Err((*error).into());
        }
        _ => {
            // Preparation cannot send to the actor. Only this attempt's exact Reserved row
            // may be released; a failed or stale CAS leaves the outcome conservative.
            if receipt::release(&keys, reserved).await.is_err() {
                return Err(unknown().into());
            }
            return Err(
                command_error(Reason::NotAvailable, "merge preparation failed; retry").into(),
            );
        }
    };
    let Some(key_store) = keys.durable() else {
        return Err(unknown().into());
    };
    let digest = domain::digest(
        key_store,
        thread_id.as_str(),
        target_thread_id.as_str(),
        run_id.as_ref().map(|id| id.as_str()),
    );
    let admitting = receipt::admit(&keys, reserved, boundary)
        .await
        .map_err(|_| Refused::from(unknown()))?;
    #[cfg(test)]
    {
        let pause = MERGE_TEST_ADMIT_PAUSE
            .lock()
            .unwrap()
            .remove(&client_request_id);
        if let Some(pause) = pause {
            let _ = pause.entered.send(());
            let _ = pause.release.await;
        }
    }
    let input = NewInput {
        from: InputSource::System,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text: summary,
        attachments: vec![],
        context_records: vec![],
        mode: Some(InputMode::Followup),
        client_request_id: client_request_id.clone(),
        kind: Some(InputKind::MergeBack),
        source: Some(selected),
        request_hash: Some(digest),
        target_boundary: Some(cursor),
        caller_run,
        model_override: None,
    };
    let (tx, rx) = oneshot::channel();
    if !host.send(&target_thread_id, Msg::Input(input, tx)) {
        let code = Rejection::AdmissionRefused;
        if receipt::reject_admitting(
            &keys,
            admitting,
            code.clone(),
            crate::thread_actions::now_ms(),
        )
        .await
        .is_err()
        {
            return Err(unknown().into());
        }
        return Err(merge_rejection(code).into());
    }
    match rx.await {
        Ok(Ok(ack)) => {
            #[cfg(test)]
            {
                let mut fail = MERGE_TEST_FAIL_SETTLEMENT.lock().unwrap();
                if fail.remove(&client_request_id) {
                    return Err(unknown().into());
                }
            }
            receipt::accept(
                &keys,
                admitting,
                target_thread_id.to_string(),
                ack.input_id.to_string(),
                crate::thread_actions::now_ms(),
            )
            .await
            .map_err(|_| Refused::from(unknown()))?;
            Ok(CommandValue {
                thread_id: Some(target_thread_id),
                input_id: Some(ack.input_id),
                run_id: ack.run_id,
                ..Default::default()
            })
        }
        Ok(Err(refusal)) if refusal.passing => {
            if receipt::release_admitting(&keys, admitting).await.is_err() {
                return Err(unknown().into());
            }
            Err(refusal.into())
        }
        Ok(Err(refusal)) if refusal.code == Reason::NotAllowed => {
            let code = Rejection::AdmissionRefused;
            if receipt::reject_admitting(
                &keys,
                admitting,
                code.clone(),
                crate::thread_actions::now_ms(),
            )
            .await
            .is_err()
            {
                return Err(unknown().into());
            }
            Err(merge_rejection(code).into())
        }
        _ => {
            let _ = receipt::unresolved(&keys, admitting).await;
            Err(unknown().into())
        }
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
fn execute_part(frame: &Command) -> u8 {
    match frame {
        Command::ForgetMachine { .. }
        | Command::ForkThread { .. }
        | Command::TrustMachine { .. }
        | Command::WorkspaceWriteFile { .. } => 0,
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
        | Command::ListDesktopApps { .. }
        | Command::RevokeComputerUseApp { .. }
        | Command::StopComputerUse { .. }
        | Command::ResumeComputerUse { .. }
        | Command::CreateAttachmentUploadUrl { .. }
        | Command::CreatePhoneInvite { .. }
        | Command::GetThreadWorkspaceStatus { .. }
        | Command::ListWorktrees { .. }
        | Command::RemoveWorktree { .. }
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
        | Command::DeleteProviderInstance { .. }
        | Command::ListBotNotes { .. }
        | Command::ListBotProposals { .. }
        | Command::ResolveBotProposal { .. }
        | Command::RefreshProviders { .. }
        | Command::RestoreBot { .. }
        | Command::SetProviderInstance { .. }
        | Command::UpdateBot { .. }
        | Command::WorkStallWait { .. }
        | Command::WorkStallStop { .. }
        | Command::ListBotWork { .. }
        | Command::WriteBotNotes { .. } => 6,
        Command::AcceptAcpRegistryUrlAuth { .. }
        | Command::PrepareAcpRegistryAgent { .. }
        | Command::ProviderAuthCancel { .. }
        | Command::ProviderAuthLogout { .. }
        | Command::ProviderAuthRespond { .. }
        | Command::ProviderAuthStart { .. }
        | Command::ProviderInstallCancel { .. }
        | Command::ProviderInstallStart { .. }
        | Command::SearchAcpRegistry { .. } => 7,
        Command::ChangeThreadWorkspace { .. }
        | Command::CreateAssetUrl { .. }
        | Command::ArtifactRenderOpen { .. }
        | Command::NativeAppIconUrl { .. }
        | Command::CreateProject { .. }
        | Command::CloneProject { .. }
        | Command::CancelProjectClone { .. }
        | Command::DeleteProject { .. }
        | Command::GetTurnItem { .. }
        | Command::HandoffWorktree { .. }
        | Command::MarkRead { .. }
        | Command::OpenProjectFolder { .. }
        | Command::RetryThread { .. }
        | Command::ApproveWorktreeScript { .. }
        | Command::UpdateProject { .. } => 8,
        Command::ClientSettingsUpdate { .. }
        | Command::RemoveMcpServer { .. }
        | Command::RescanGlobalSkills { .. }
        | Command::UpdateSettings { .. }
        | Command::UpsertMcpServer { .. } => 9,
        Command::GitRunAction { .. } => 14,
        Command::PullRequestRunAction { .. }
        | Command::PullRequestUpdate { .. }
        | Command::PullRequestComment { .. }
        | Command::PullRequestUpdateComment { .. }
        | Command::PullRequestSubmitReview { .. }
        | Command::PullRequestReplyThread { .. }
        | Command::PullRequestSetThreadResolution { .. }
        | Command::PullRequestSetReaction { .. }
        | Command::PullRequestSetFileViewed { .. }
        | Command::PullRequestRequestReviewers { .. }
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
        | Command::QueryUsage { .. }
        | Command::ClientSettingsGet { .. }
        | Command::KeybindingsGet { .. }
        | Command::MeasureStorage { .. }
        | Command::KeybindingsSave { .. }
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
        | Command::McpAppRequest { .. }
        | Command::SubscribeCards { .. }
        | Command::SetPush { .. }
        | Command::SetCardsOpen { .. }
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
        | Command::PullRequestAssigneeCandidates { .. }
        | Command::PullRequestCheckLog { .. }
        | Command::PullRequestWorkflowRuns { .. }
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
        | Command::ScreenTabEvent { .. } => 10,
        Command::MemoryListFiles { .. }
        | Command::MemoryReadFile { .. }
        | Command::MemoryWriteFile { .. }
        | Command::MemorySearch { .. }
        | Command::MemoryForget { .. }
        | Command::MemorySyncNow { .. }
        | Command::MemoryCompact { .. }
        | Command::MemoryRebuildIndex { .. }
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
        | Command::LanLease { .. }
        | Command::TailnetPeersList { .. }
        | Command::IdentityRead { .. }
        | Command::IdentitySet { .. }
        | Command::FleetUpdateCheck { .. }
        | Command::FleetUpdateApply { .. }
        | Command::OpencodexSync { .. }
        | Command::ImportFromDev { .. }
        | Command::DismissDevImportOffer { .. } => 13,
        Command::LinkThreadPullRequest { .. }
        | Command::UnlinkThreadPullRequest { .. }
        | Command::WatchThreadPullRequest { .. } => 16,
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
            crate::forge::ws::pr_writes::execute_write(host, &host.inner.forge, frame)
                .await
                .map_err(Into::into)
        }),
        16 => Box::pin(execute_16(host, frame)),
        _ => Box::pin(execute_10(host, frame, arrived)),
    }
}

fn schedule_command_error(
    error: crate::scheduled_tasks::ScheduleError,
) -> crate::api::CommandError {
    use crate::scheduled_tasks::ScheduleError;
    match error {
        ScheduleError::NotFound(msg) => command_error(Reason::ScheduledTaskNotFound, msg),
        ScheduleError::InvalidRequest(msg) => command_error(Reason::InvalidRequest, msg),
        ScheduleError::PermissionDenied(msg) => command_error(Reason::NotAllowed, msg),
        ScheduleError::Conflict(msg) => command_error(Reason::ScheduledTaskBusy, msg),
        ScheduleError::Internal(msg) => command_error(Reason::Internal, msg),
    }
}

fn validate_ws_schedule(schedule: &goat2_contracts::ScheduledTaskSchedule) -> Result<(), String> {
    use crate::mcp::schedule::{MIN_INTERVAL_MS, validate_time_of_day};
    use goat2_contracts::ScheduledTaskSchedule;
    match schedule {
        ScheduledTaskSchedule::Interval { every_ms } => {
            if *every_ms < MIN_INTERVAL_MS {
                return Err(format!(
                    "schedule.everyMs must be at least {MIN_INTERVAL_MS} (1 minute)"
                ));
            }
            Ok(())
        }
        ScheduledTaskSchedule::FixedTime {
            time_of_day,
            weekdays,
        } => {
            validate_time_of_day(time_of_day)?;
            if let Some(days) = weekdays {
                if days.is_empty() || days.len() > 7 {
                    return Err("schedule.weekdays must contain between 1 and 7 days".into());
                }
                let mut seen = [false; 7];
                for &d in days {
                    if d > 6 {
                        return Err("schedule.weekdays entries must be integers in 0..=6".into());
                    }
                    if seen[d as usize] {
                        return Err("schedule.weekdays must not contain duplicate days".into());
                    }
                    seen[d as usize] = true;
                }
            }
            Ok(())
        }
        ScheduledTaskSchedule::Webhook { .. } => Ok(()),
    }
}

async fn execute_12(host: &Host, frame: Command) -> Executed {
    use crate::mcp::schedule::{
        MAX_ID_UTF16, validate_nonblank_bounded, validate_prompt, validate_title,
    };
    let svc = &host.inner.scheduled_tasks;
    match frame {
        Command::ListScheduledTasks { project_id, .. } => {
            if let Some(pid) = project_id.as_deref()
                && let Err(msg) = validate_nonblank_bounded("projectId", pid, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let filter = project_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let tasks = svc
                .list_tasks(filter)
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            Ok(CommandValue {
                scheduled_tasks: Some(tasks.into_iter().map(Into::into).collect()),
                ..CommandValue::default()
            })
        }
        Command::CreateScheduledTask {
            project_id,
            title,
            prompt,
            schedule,
            notification_policy,
            enabled,
            bound_thread_id,
            fresh_session,
            ..
        } => {
            if fresh_session == Some(true) {
                return Err(command_error(
                    Reason::NotAvailable,
                    "freshSession is not available yet; omit boundThreadId for a fresh thread per run",
                )
                .into());
            }
            if let Err(msg) = validate_prompt(&prompt) {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Some(t) = title.as_deref()
                && let Err(msg) = validate_title(t)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Some(pid) = project_id.as_deref()
                && let Err(msg) = validate_nonblank_bounded("projectId", pid, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Some(tid) = bound_thread_id.as_deref()
                && let Err(msg) = validate_nonblank_bounded("boundThreadId", tid, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Err(msg) = validate_ws_schedule(&schedule) {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let stored_schedule: crate::scheduled_tasks::StoredSchedule = schedule.into();
            if stored_schedule.is_webhook() {
                return Err(command_error(
                    Reason::NotAvailable,
                    "webhook scheduled tasks are not available yet; use interval or fixed_time schedules",
                )
                .into());
            }
            let explicit_project_id = project_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let resolved_bound = bound_thread_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let bound_card = match resolved_bound.as_deref() {
                Some(tid) => match host.inner.store.card(&ThreadId::new(tid.to_owned())) {
                    Some(card) => Some(card),
                    None => {
                        return Err(command_error(
                            Reason::ThreadNotFound,
                            format!("bound thread '{tid}' not found"),
                        )
                        .into());
                    }
                },
                None => None,
            };
            let resolved_project_id = if let Some(card) = bound_card.as_ref() {
                let bound_project = card
                    .project_id
                    .as_ref()
                    .map(|p| p.as_str().to_owned())
                    .unwrap_or_else(|| "default".to_owned());
                if let Some(explicit) = explicit_project_id.as_deref()
                    && explicit != bound_project
                {
                    return Err(command_error(
                        Reason::InvalidRequest,
                        "boundThreadId belongs to a different project than projectId",
                    )
                    .into());
                }
                bound_project
            } else {
                explicit_project_id.unwrap_or_else(|| "default".to_owned())
            };
            let resolved_title = title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| crate::scheduled_tasks::derive_schedule_title(&prompt));
            let (creator_model_selection, creator_runtime_mode, creator_cwd) = bound_card
                .map(|c| {
                    let cwd = c.resolved_cwd().to_owned();
                    (
                        Some(c.engine.model_selection),
                        Some(c.engine.runtime_mode),
                        Some(cwd),
                    )
                })
                .unwrap_or((None, None, None));
            let req = crate::scheduled_tasks::CreateTaskRequest {
                project_id: resolved_project_id,
                title: resolved_title,
                prompt,
                enabled: enabled.unwrap_or(true),
                bound_thread_id: resolved_bound,
                fresh_session: false,
                schedule: stored_schedule,
                notification_policy: notification_policy
                    .map(Into::into)
                    .unwrap_or(crate::scheduled_tasks::StoredNotificationPolicy::AllRuns),
                webhook_secret: None,
                webhook_signature_secret_ref: None,
                creator_model_selection,
                creator_runtime_mode,
                creator_cwd,
            };
            let view = svc
                .create_task(req)
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            Ok(CommandValue {
                scheduled_task: Some(Box::new(view.into())),
                ..CommandValue::default()
            })
        }
        Command::UpdateScheduledTask {
            scheduled_task_id,
            title,
            prompt,
            schedule,
            notification_policy,
            enabled,
            bound_thread_id,
            fresh_session,
            ..
        } => {
            if let Err(msg) =
                validate_nonblank_bounded("scheduledTaskId", &scheduled_task_id, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if fresh_session == Some(true) {
                return Err(command_error(
                    Reason::NotAvailable,
                    "freshSession is not available yet; unbind boundThreadId for a fresh thread per run",
                )
                .into());
            }
            if let Some(p) = prompt.as_deref()
                && let Err(msg) = validate_prompt(p)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Some(t) = title.as_deref()
                && let Err(msg) = validate_title(t)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Some(sched) = schedule.as_ref()
                && let Err(msg) = validate_ws_schedule(sched)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let stored_schedule = schedule.map(crate::scheduled_tasks::StoredSchedule::from);
            if stored_schedule
                .as_ref()
                .is_some_and(crate::scheduled_tasks::StoredSchedule::is_webhook)
            {
                return Err(command_error(
                    Reason::NotAvailable,
                    "webhook scheduled tasks are not available yet; use interval or fixed_time schedules",
                )
                .into());
            }
            if let Some(tid) = bound_thread_id.as_ref().and_then(|o| o.as_deref()) {
                if let Err(msg) = validate_nonblank_bounded("boundThreadId", tid, MAX_ID_UTF16) {
                    return Err(command_error(Reason::InvalidRequest, msg).into());
                }
                let trimmed_tid = tid.trim();
                let Some(card) = host
                    .inner
                    .store
                    .card(&ThreadId::new(trimmed_tid.to_owned()))
                else {
                    return Err(command_error(
                        Reason::ThreadNotFound,
                        format!("bound thread '{trimmed_tid}' not found"),
                    )
                    .into());
                };
                if let Ok(Some(existing)) = svc.get_task(&scheduled_task_id) {
                    let bound_project = card
                        .project_id
                        .as_ref()
                        .map(|p| p.as_str())
                        .unwrap_or("default");
                    if existing.project_id != bound_project {
                        return Err(command_error(
                            Reason::InvalidRequest,
                            "boundThreadId belongs to a different project than the scheduled task",
                        )
                        .into());
                    }
                }
            }
            let req = crate::scheduled_tasks::UpdateTaskRequest {
                id: scheduled_task_id,
                caller_project_id: None,
                title,
                prompt,
                enabled,
                bound_thread_id,
                fresh_session,
                schedule: stored_schedule,
                notification_policy: notification_policy.map(Into::into),
                ..Default::default()
            };
            let view = svc
                .update_task(req)
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            Ok(CommandValue {
                scheduled_task: Some(Box::new(view.into())),
                ..CommandValue::default()
            })
        }
        Command::DeleteScheduledTask {
            scheduled_task_id, ..
        } => {
            if let Err(msg) =
                validate_nonblank_bounded("scheduledTaskId", &scheduled_task_id, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let deleted = svc
                .delete_task(&scheduled_task_id, None)
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            if !deleted {
                return Err(command_error(
                    Reason::ScheduledTaskNotFound,
                    format!("scheduled task '{scheduled_task_id}' not found"),
                )
                .into());
            }
            Ok(CommandValue {
                scheduled_task_deleted: Some(true),
                ..CommandValue::default()
            })
        }
        Command::RunScheduledTask {
            scheduled_task_id, ..
        } => {
            if let Err(msg) =
                validate_nonblank_bounded("scheduledTaskId", &scheduled_task_id, MAX_ID_UTF16)
            {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let outcome = svc
                .run_now(host, &scheduled_task_id, None)
                .await
                .map_err(|e| Refused::from(schedule_command_error(e)))?;
            Ok(CommandValue {
                scheduled_task_run: Some(Box::new(outcome.into())),
                ..CommandValue::default()
            })
        }
        _ => Err(command_error(Reason::InvalidRequest, "unexpected scheduled task command").into()),
    }
}

async fn execute_13(host: &Host, frame: Command) -> Executed {
    match frame {
        Command::SshHostPrepare {
            host: ssh_host,
            archive,
            binary,
            sha256,
            base_url,
            version,
            data_dir,
            join_code,
            port,
            force_upgrade,
            ..
        } => {
            if let Err(msg) = crate::ssh::host_prepare::validate_ssh_host_alias(&ssh_host) {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            let req = crate::ssh::host_prepare::SshHostPrepareRequest {
                host: ssh_host,
                archive: archive.map(std::path::PathBuf::from),
                binary: binary.map(std::path::PathBuf::from),
                sha256,
                base_url,
                version,
                data_dir,
                join_code,
                port,
                force_upgrade: force_upgrade.unwrap_or(false),
            };
            let transport = host.ssh_transport();
            let result = crate::ssh::host_prepare::prepare_host(transport.as_ref(), &req).await;
            Ok(CommandValue {
                ssh_host_prepare: Some(Box::new(result)),
                ..CommandValue::default()
            })
        }
        Command::FleetUpdateCheck {
            include_runtimes,
            hosts,
            force,
            ..
        } => {
            let updater = host.fleet_updater();
            let mut result = updater
                .check_with_force(
                    include_runtimes.unwrap_or(true),
                    hosts,
                    force.unwrap_or(false),
                )
                .await;
            result.auto_update = crate::auto_update::fleet_states(host, &result);
            Ok(CommandValue {
                fleet_update_check: Some(Box::new(result)),
                ..CommandValue::default()
            })
        }
        Command::FleetUpdateApply {
            server_ids,
            runtime_ids,
            ..
        } => {
            let updater = host.fleet_updater();
            let result = updater.apply(server_ids, runtime_ids).await;
            Ok(CommandValue {
                fleet_update_apply: Some(Box::new(result)),
                ..CommandValue::default()
            })
        }
        Command::OpencodexSync { hosts, .. } => {
            let updater = host.fleet_updater();
            let result = updater.opencodex_sync(hosts).await;
            Ok(CommandValue {
                opencodex_sync: Some(Box::new(result)),
                ..CommandValue::default()
            })
        }
        Command::SshHostsList { .. } => {
            let connector = host.ssh_connector();
            let list = tokio::task::spawn_blocking(move || connector.list())
                .await
                .map_err(|e| command_error(Reason::Internal, format!("ssh hosts: {e}")))?;
            Ok(CommandValue {
                ssh_hosts: Some(Box::new(list)),
                ..CommandValue::default()
            })
        }
        Command::SshConnect {
            target,
            user,
            port,
            trust_token,
            ..
        } => {
            let connector = host.ssh_connector();
            let join = crate::ssh_connect::HostFleetJoin { host };
            let result = connector
                .connect(
                    &join,
                    &target,
                    user.as_deref(),
                    port,
                    trust_token.as_deref(),
                )
                .await;
            Ok(CommandValue {
                ssh_connect: Some(Box::new(result)),
                ..CommandValue::default()
            })
        }
        Command::SshForget { alias, .. } => {
            let connector = host.ssh_connector();
            let forgotten = tokio::task::spawn_blocking(move || connector.forget(&alias))
                .await
                .map_err(|e| command_error(Reason::Internal, format!("ssh forget: {e}")))?
                .map_err(|m| command_error(Reason::InvalidRequest, m))?;
            Ok(CommandValue {
                ssh_forget: Some(Box::new(forgotten)),
                ..CommandValue::default()
            })
        }
        Command::CodeJoinStart { address, name, .. } => {
            let address = address
                .parse::<std::net::IpAddr>()
                .map_err(|_| command_error(Reason::InvalidRequest, "invalid address"))?;
            let started = host
                .code_join_state()
                .start(&host.inner.opts.data_dir, address, name)
                .await
                .map_err(code_join_error)?;
            Ok(CommandValue {
                code_join_started: Some(Box::new(started)),
                ..CommandValue::default()
            })
        }
        Command::CodeJoinFinish {
            join_id, confirm, ..
        } => {
            let result = host
                .code_join_state()
                .finish(&join_id, confirm)
                .await
                .map_err(code_join_error)?;
            if result.outcome == goat2_contracts::CodeJoinOutcome::Joined {
                // The fleet changed under this host: the status feed shows the new machine count.
                host.inner.sched.touch();
            }
            Ok(CommandValue {
                code_join_result: Some(Box::new(result)),
                ..CommandValue::default()
            })
        }
        Command::LanLease {
            lease_id, release, ..
        } => {
            // docs/design/pen-lan-off.md rule 4 B: an open Add a machine dialog keeps connections on this network open.
            let lan = &host.inner.lan;
            if !goat2_host_kit::lan_switch::HOST_DRIVES_SWITCH || lan.is_relay_only() {
                return Err(command_error(
                    Reason::NotAvailable,
                    "This machine does not open connections on this network (relay only).",
                )
                .into());
            }
            let now = std::time::Instant::now();
            if release {
                lan.release(&lease_id);
            } else {
                lan.lease(&lease_id, now);
            }
            let setting = host.inner.settings.get().lan_connections;
            Ok(CommandValue {
                lan_connections: Some(Box::new(lan.status(setting, now))),
                ..CommandValue::default()
            })
        }
        Command::CodeJoinAnswer { id, accept, .. } => {
            let answer = host
                .code_join_state()
                .answer(&host.inner.opts.data_dir, &id, accept)
                .await
                .map_err(code_join_error)?;
            Ok(CommandValue {
                code_join_answer: Some(Box::new(answer)),
                ..CommandValue::default()
            })
        }
        Command::TailnetPeersList { .. } => {
            let peers = crate::tailnet::list(
                &host.inner.opts.data_dir,
                host.identity_probes(),
                host.goat_probe(),
            )
            .await;
            Ok(CommandValue {
                tailnet_peers: Some(Box::new(peers)),
                ..CommandValue::default()
            })
        }
        Command::IdentityRead { .. } => {
            let identity =
                crate::identity::read(&host.inner.opts.data_dir, host.identity_probes()).await;
            Ok(CommandValue {
                identity: Some(Box::new(identity)),
                ..CommandValue::default()
            })
        }
        Command::IdentitySet {
            owner_name,
            machine_name,
            ..
        } => {
            let identity = crate::identity::set(
                &host.inner.opts.data_dir,
                host.identity_probes(),
                owner_name,
                machine_name,
            )
            .await
            .map_err(|e| match e {
                crate::identity::IdentityError::Invalid(m) => {
                    command_error(Reason::InvalidRequest, m)
                }
                crate::identity::IdentityError::Unavailable(m) => {
                    command_error(Reason::NotAvailable, m)
                }
            })?;
            Ok(CommandValue {
                identity: Some(Box::new(identity)),
                ..CommandValue::default()
            })
        }
        Command::ImportFromDev { .. } => match host.import_from_dev().await {
            Ok(report) => Ok(CommandValue {
                dev_import: Some(report),
                ..CommandValue::default()
            }),
            Err(crate::dev_import::DevImportError::Unavailable(msg)) => {
                Err(Refused::passing(Reason::NotAvailable, msg))
            }
            Err(crate::dev_import::DevImportError::Internal(msg)) => {
                Err(Refused::passing(Reason::Internal, msg))
            }
        },
        Command::DismissDevImportOffer { .. } => {
            let host_clone = host.clone();
            let result = tokio::task::spawn_blocking(move || host_clone.dismiss_dev_import_offer())
                .await
                .map_err(|e| command_error(Reason::Internal, format!("dev import dismiss: {e}")))?;
            match result {
                Ok(()) => Ok(CommandValue {
                    accepted: Some(true),
                    ..CommandValue::default()
                }),
                Err(crate::dev_import::DevImportError::Unavailable(msg)) => {
                    Err(Refused::passing(Reason::NotAvailable, msg))
                }
                Err(crate::dev_import::DevImportError::Internal(msg)) => {
                    Err(Refused::passing(Reason::Internal, msg))
                }
            }
        }
        _ => Err(command_error(Reason::InvalidRequest, "unexpected fleet updater command").into()),
    }
}

async fn execute_11(host: &Host, frame: Command) -> Executed {
    let mem = &host.inner.memory;
    let res = match frame {
        Command::MemoryListFiles {
            prefix,
            include_conflicts,
            ..
        } => crate::memory::commands::list_files(mem, prefix, include_conflicts).await,
        Command::MemoryReadFile {
            path,
            include_history,
            ..
        } => crate::memory::commands::read_file(mem, path, include_history).await,
        Command::MemoryWriteFile {
            path,
            content,
            base_revision,
            allow_shrink,
            ..
        } => {
            crate::memory::commands::write_file(mem, path, content, base_revision, allow_shrink)
                .await
        }
        Command::MemorySearch {
            query,
            scope,
            project_key,
            thread_id,
            limit,
            ..
        } => {
            crate::memory::commands::search(mem, query, scope, project_key, thread_id, limit).await
        }
        Command::MemoryForget {
            memory_id,
            sentence,
            source_id,
            path,
            ..
        } => crate::memory::commands::forget(mem, memory_id, sentence, source_id, path).await,
        Command::MemorySyncNow { device_id, .. } => {
            crate::memory::commands::sync_now(mem, device_id).await
        }
        Command::MemoryCompact { .. } => crate::memory::commands::compact(mem).await,
        Command::MemoryRebuildIndex { .. } => crate::memory::commands::rebuild_index(mem).await,
        Command::MemoryDreamNow { dry_run, .. } => {
            crate::memory::commands::dream_now(mem, dry_run).await
        }
        Command::MemoryCancelDream { .. } => crate::memory::commands::cancel_dream(mem).await,
        Command::MemoryDreamPending { .. } => crate::memory::commands::dream_pending(mem).await,
        Command::MemoryDreamResolve {
            approve,
            expected_run_id,
            ..
        } => crate::memory::commands::resolve_dream(mem, approve, expected_run_id).await,
        Command::MemoryTurnReceipt {
            thread_id, turn_id, ..
        } => crate::memory::commands::turn_receipt(mem, thread_id, turn_id).await,
        Command::MemoryApprovePendingL1 { run_id, .. } => {
            // Keep the added approval futures off execute_11's debug stack: merge_test runs on
            // the standard 2 MiB test stack and holds the command dispatcher at deep call sites.
            Box::pin(crate::memory::commands::approve_pending_l1(mem, run_id)).await
        }
        Command::MemoryRejectPendingL1 { run_id, .. } => {
            Box::pin(crate::memory::commands::reject_pending_l1(mem, run_id)).await
        }
        Command::MemoryListHistoryRuns { limit, kind, .. } => {
            crate::memory::commands::list_history_runs(mem, limit, kind).await
        }
        Command::MemoryRevertRun { run_id, path, .. } => {
            crate::memory::commands::revert_run(mem, run_id, path).await
        }
        Command::MemorySemanticAction { action, .. } => {
            crate::memory::commands::semantic_action(mem, action).await
        }
        Command::MemoryRemoveFile {
            path,
            base_revision,
            ..
        } => crate::memory::commands::remove_file(mem, path, base_revision).await,
        Command::MemoryEffectivePrompt { bot_id, .. } => {
            // Preview exactly what that bot's sessions receive: its own isolation flag decides
            // whether the shared USER.md / MEMORY.md slots are included.
            let exclude_shared_memory = bot_id.as_deref().is_some_and(|id| {
                host.bot(&goat2_contracts::BotId::new(id))
                    .is_none_or(|bot| {
                        !crate::bot::capabilities::effective_bot_capabilities(&bot).personal_memory
                    })
            });
            crate::memory::commands::effective_prompt(mem, bot_id, exclude_shared_memory).await
        }
        _ => Err(command_error(
            Reason::InvalidRequest,
            "unexpected memory command",
        )),
    };
    res.map_err(Into::into)
}

#[allow(unused_variables)]
async fn execute_0(host: &Host, frame: Command, arrived: tokio::time::Instant) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        Command::ForkThread {
            client_request_id,
            thread_id,
            capabilities,
            parent,
            run_id,
            title,
            worktree,
            ..
        } => super::fork::coordinator::fork_thread(
            host,
            super::fork::coordinator::ForkRequest {
                request_id: client_request_id,
                source_id: thread_id,
                parent,
                run_id,
                title,
                worktree,
                requested: capabilities,
            },
        )
        .await
        .map(|id| thread_value(&id)),
        // A Files tab save resolves the named thread's workspace on this host. The client-supplied
        // cwd cannot select a different checkout.
        Command::WorkspaceWriteFile {
            cwd: _,
            thread_id,
            relative_path,
            contents,
            expected_version,
            text_format,
            ..
        } => {
            let card = store
                .card(&thread_id)
                .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
            if card.kind != ThreadKind::User && card.workspace.is_none() {
                return Err(crate::files::file_io::FileFailure::WorkspacePathOutsideRoot
                    .to_command_error()
                    .into());
            }
            if card.workspace.as_ref().is_some_and(|workspace| {
                workspace.preparation.is_some()
                    && workspace.preparation != Some(goat2_contracts::WorktreePreparation::Ready)
            }) {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "The thread workspace is not ready.",
                ));
            }
            let cwd = crate::worktree::wiring::resolve_thread_cwd(&card)
                .await
                .map_err(|_| {
                    Refused::passing(Reason::NotAvailable, "The thread workspace is unavailable.")
                })?;
            if cwd.trim().is_empty() {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "The thread workspace is unavailable.",
                ));
            }
            let written = tokio::task::spawn_blocking(move || {
                if !crate::files::file_io::known_workspace(&cwd, &[std::path::PathBuf::from(&cwd)])
                {
                    return Err(crate::files::file_io::FileFailure::WorkspacePathOutsideRoot);
                }
                let written = crate::files::file_io::write(
                    cwd.as_str(),
                    &relative_path,
                    &contents,
                    expected_version.as_deref(),
                    text_format.as_ref(),
                );
                if written.is_ok() {
                    crate::files::FilesService::shared().search_written(cwd.as_str());
                }
                written
            })
            .await
            .map_err(|_| command_error(Reason::Internal, "the file save did not finish"))?;
            match written {
                Ok(written) => Ok(CommandValue {
                    workspace_file_written: Some(written),
                    ..Default::default()
                }),
                Err(failure) => Err(failure.to_command_error().into()),
            }
        }
        Command::ForgetMachine { node_id, .. } => {
            let links = host.inner.pen_links.lock().expect("pen links").clone();
            match links {
                None => Err(Refused::passing(
                    Reason::NotAvailable,
                    "remote machines are not available on this host now",
                )),
                Some(links) if links.forget(&node_id) => Ok(CommandValue::default()),
                Some(_) => Err(command_error(
                    Reason::MachineNotFound,
                    "no remote machine is bound to that device id",
                )
                .into()),
            }
        }
        Command::TrustMachine {
            pen_node_id,
            device_id,
            ..
        } => {
            let links = host.inner.pen_links.lock().expect("pen links").clone();
            match links.map(|links| links.trust(&pen_node_id, &device_id)) {
                None => Err(Refused::passing(
                    Reason::NotAvailable,
                    "remote machines are not available on this host now",
                )),
                Some(crate::pen_links::Trust::Done) => Ok(CommandValue::default()),
                Some(crate::pen_links::Trust::NoAlert) => Err(command_error(
                    Reason::MachineNotFound,
                    "no identity alert for that Pen node",
                )
                .into()),
                Some(crate::pen_links::Trust::Changed) => Err(command_error(
                    Reason::IdentityChanged,
                    "the machine's identity changed since it was shown",
                )
                .into()),
            }
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

/// The remote branch of execute_1's StartThread (person-origin start on another machine).
#[inline(never)]
async fn execute_remote_start(host: &Host, frame: Command) -> Executed {
    let Command::StartThread {
        machine: Some(machine),
        client_request_id,
        kind,
        title,
        bot_id,
        parent,
        side_chat_of,
        model_selection,
        runtime_mode,
        interaction_mode,
        cwd,
        text,
        attachments,
        mode,
        workspace_strategy,
        project_id,
        ..
    } = frame
    else {
        return Err(command_error(Reason::InvalidRequest, "not a remote thread start").into());
    };
    if kind != ThreadKind::User
        || bot_id.is_some()
        || parent.is_some()
        || side_chat_of.is_some()
        || attachments.as_ref().is_some_and(|a| !a.is_empty())
        || mode.is_some()
    {
        return Err(
            command_error(Reason::InvalidRequest, "unsupported remote start options").into(),
        );
    }
    let model_selection = model_selection
        .ok_or_else(|| command_error(Reason::InvalidRequest, "modelSelection is required"))?;
    if runtime_mode
        .as_ref()
        .is_some_and(|m| crate::bot::routing::exceeds(&RuntimeMode::FullAccess, m))
    {
        return Err(command_error(Reason::NotAllowed, "unsupported runtime mode").into());
    }
    // Boxed: the peer dial and handshake would otherwise grow every command future (stack overflow in debug tests).
    Box::pin(crate::mcp::remote_dispatch::ui_start_remote(
        host,
        &machine,
        crate::mcp::remote_dispatch::UiStartRequest {
            client_request_id,
            title,
            model_selection,
            runtime_mode,
            interaction_mode,
            cwd,
            text,
            workspace_strategy,
            project_id,
        },
    ))
    .await
}

#[allow(unused_variables)]
async fn execute_1(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
    conn_id: u64,
    conn_alive: Option<&Arc<std::sync::atomic::AtomicBool>>,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        Command::RetryMachine { machine, .. } => {
            if crate::api::WsHost::this_machine(host)
                .is_some_and(|local| local.node_id == machine.node_id)
            {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "the local machine cannot be retried",
                )
                .into());
            }
            let links = host.inner.pen_links.lock().expect("pen links").clone();
            let Some(links) = links else {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "remote machines are not available on this host now",
                ));
            };
            match links.retry_machine(&machine.node_id) {
                Ok(()) => Ok(CommandValue::default()),
                Err(crate::pen_links::MachineOpError::NotFound) => Err(command_error(
                    Reason::MachineNotFound,
                    "no authorized remote machine matches that device id",
                )
                .into()),
                Err(crate::pen_links::MachineOpError::IdentityMismatch) => Err(command_error(
                    Reason::IdentityChanged,
                    "the remote machine failed Pen 2 identity verification",
                )
                .into()),
                Err(crate::pen_links::MachineOpError::VersionMismatch) => Err(Refused::passing(
                    Reason::NotAvailable,
                    "the remote machine runs an incompatible mesh protocol version",
                )),
                Err(
                    crate::pen_links::MachineOpError::Unreachable
                    | crate::pen_links::MachineOpError::InvalidInterest,
                ) => Err(Refused::passing(
                    Reason::NotAvailable,
                    "the remote machine cannot be retried",
                )),
            }
        }
        Command::SetMachineEnabled {
            machine, enabled, ..
        } => {
            if crate::api::WsHost::this_machine(host)
                .is_some_and(|local| local.node_id == machine.node_id)
            {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "the local machine cannot be switched off here",
                )
                .into());
            }
            let links = host.inner.pen_links.lock().expect("pen links").clone();
            let Some(links) = links else {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "remote machines are not available on this host now",
                ));
            };
            match links.set_machine_enabled(&machine.node_id, enabled) {
                Ok(()) => Ok(CommandValue::default()),
                Err(crate::pen_links::MachineEnableError::NotFound) => Err(command_error(
                    Reason::MachineNotFound,
                    "no authorized remote machine matches that device id",
                )
                .into()),
                Err(crate::pen_links::MachineEnableError::Persist(_)) => Err(Refused::passing(
                    Reason::NotAvailable,
                    "the machine setting could not be saved",
                )),
            }
        }
        Command::OpenMachine { machine, .. } => {
            if crate::api::WsHost::this_machine(host)
                .is_some_and(|local| local.node_id == machine.node_id)
            {
                return Ok(CommandValue::default());
            }
            let links = host.inner.pen_links.lock().expect("pen links").clone();
            let Some(links) = links else {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "remote machines are not available on this host now",
                ));
            };
            match links
                .open_machine(conn_id, conn_alive, &machine.node_id)
                .await
            {
                Ok(()) => Ok(CommandValue::default()),
                Err(crate::pen_links::MachineOpError::NotFound) => Err(command_error(
                    Reason::MachineNotFound,
                    "no authorized remote machine matches that device id",
                )
                .into()),
                Err(crate::pen_links::MachineOpError::IdentityMismatch) => Err(command_error(
                    Reason::IdentityChanged,
                    "the remote machine failed Pen 2 identity verification",
                )
                .into()),
                Err(crate::pen_links::MachineOpError::VersionMismatch) => Err(Refused::passing(
                    Reason::NotAvailable,
                    "the remote machine runs an incompatible mesh protocol version",
                )),
                Err(crate::pen_links::MachineOpError::Unreachable) => Err(Refused::passing(
                    Reason::NotAvailable,
                    "the remote machine could not be reached over Pen 2",
                )),
                Err(crate::pen_links::MachineOpError::InvalidInterest) => Err(command_error(
                    Reason::InvalidRequest,
                    "invalid machine interest level",
                )
                .into()),
            }
        }
        Command::SetMachineInterest { machine, level, .. } => {
            if matches!(level, goat2_contracts::MachineInterest::Unknown(_)) {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "unsupported machine interest level",
                )
                .into());
            }
            if crate::api::WsHost::this_machine(host)
                .is_some_and(|local| local.node_id == machine.node_id)
            {
                return Ok(CommandValue::default());
            }
            let links = host.inner.pen_links.lock().expect("pen links").clone();
            let Some(links) = links else {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "remote machines are not available on this host now",
                ));
            };
            match links.set_machine_interest(conn_id, conn_alive, &machine.node_id, level) {
                Ok(()) => Ok(CommandValue::default()),
                Err(crate::pen_links::MachineOpError::NotFound) => Err(command_error(
                    Reason::MachineNotFound,
                    "no authorized remote machine matches that device id",
                )
                .into()),
                Err(crate::pen_links::MachineOpError::InvalidInterest) => Err(command_error(
                    Reason::InvalidRequest,
                    "unsupported machine interest level",
                )
                .into()),
                Err(_) => Err(Refused::passing(
                    Reason::NotAvailable,
                    "remote machine interest could not be updated",
                )),
            }
        }
        frame @ Command::StartThread {
            machine: Some(_), ..
        } => {
            // Own boxed frame: this arm's locals would otherwise sit in execute_1's debug poll frame on
            // every StartThread, and core::commands dedupe_tests merge_back_* overflowed the 2 MiB
            // test-thread stack after the remote start landed (28c6dc57b6).
            Box::pin(execute_remote_start(host, frame)).await
        }
        Command::StartThread {
            client_request_id,
            kind,
            title,
            bot_id,
            parent,
            side_chat_of,
            model_selection,
            runtime_mode,
            interaction_mode,
            cwd,
            text,
            workspace_strategy,
            project_id,
            attachments,
            context_records,
            ..
        } => {
            // S4-03: validate structured composer context records before creating the thread or
            // resolving attachments.
            let context_records = context_records.unwrap_or_default();
            if let Err(msg) = goat2_contracts::validate_composer_context_records(&context_records) {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            // C5-36: the first message's attachments are draft uploads no thread bound yet,
            // checked before the thread is made; bound to it right before its first input.
            let mut attachments = attachments.unwrap_or_default();
            if let Some(refused) = check_draft_attachments(host, &attachments) {
                return Err(*refused);
            }
            // C5-22: a thread in a project (v1 thread.create projectId): unknown -> project_not_found,
            // archived -> project_archived; it starts in the project's folder unless `cwd` is given.
            let project = match &project_id {
                None => None,
                Some(pid) => {
                    let projects = host
                        .inner
                        .projects
                        .as_ref()
                        .map_err(|why| command_error(Reason::NotAvailable, why.clone()))?
                        .clone();
                    let found = crate::projects::frames::project_for_new_thread(&projects, pid)
                        .map_err(|e| Refused::from(*e))?;
                    Some((projects, found))
                }
            };
            let main = match &side_chat_of {
                Some(id) => {
                    if kind != ThreadKind::User || parent.is_some() || bot_id.is_some() {
                        return Err(command_error(
                            Reason::NotAllowed,
                            "a side chat must be an independent user thread",
                        )
                        .into());
                    }
                    let card = store.card(id).ok_or_else(|| {
                        command_error(Reason::ThreadNotFound, "main thread not found")
                    })?;
                    if card.side_chat_of.is_some() {
                        return Err(command_error(
                            Reason::NotAllowed,
                            "a side chat cannot have a side chat (depth 1)",
                        )
                        .into());
                    }
                    if card.archived_at.is_some() {
                        return Err(command_error(
                            Reason::NotAllowed,
                            "unarchive the main thread before opening a new side chat",
                        )
                        .into());
                    }
                    Some(card)
                }
                None => None,
            };
            let title = title.unwrap_or_else(|| match &main {
                Some(card) => format!("Side chat: {}", card.title),
                None => first_line_title(text.as_deref().unwrap_or("")),
            });
            let cwd = cwd
                .or_else(|| {
                    project
                        .as_ref()
                        .map(|(_, p)| p.workspace_root.as_str().to_owned())
                })
                .unwrap_or_else(|| {
                    main.as_ref().map_or_else(
                        || host.inner.opts.default_cwd.clone(),
                        |card| card.resolved_cwd().to_owned(),
                    )
                });
            let workspace_root = std::path::PathBuf::from(&cwd);
            let mut engine = match (model_selection, main.as_ref()) {
                (Some(selection), _) => engine_config(&selection, DEFAULT_RUNTIME_MODE, cwd),
                (None, Some(card)) => EngineConfig {
                    cwd,
                    ..card.engine.clone()
                },
                (None, None) => {
                    return Err(command_error(
                        Reason::InvalidRequest,
                        "modelSelection is required",
                    )
                    .into());
                }
            };
            let mut inherited_plan = false;
            let mut reservation = None;
            let mut parent_mode = main.map(|card| card.engine.runtime_mode);
            if let Some(ref bid) = bot_id
                && host.bot(bid).is_some_and(|b| b.archived_at.is_some())
            {
                return Err(command_error(
                    Reason::NotAllowed,
                    "this bot is archived; restore it before starting a thread",
                )
                .into());
            }
            if let Some(ref parent_id) = parent
                && crate::bot::registry::bot_of_thread(host, parent_id)
                    .is_some_and(|b| b.archived_at.is_some())
            {
                return Err(command_error(
                    Reason::NotAllowed,
                    "this bot is archived; restore it before starting a worker thread",
                )
                .into());
            }
            let parent_ref = match (kind.clone(), parent) {
                (ThreadKind::Worker, Some(parent)) => {
                    let (parent_ref, parent_card, guard) =
                        admit_child(host, parent, &client_request_id)?;
                    parent_mode = Some(parent_card.engine.runtime_mode.clone());
                    inherited_plan = host.is_thread_in_plan_mode(&parent_card.id);
                    reservation = Some(guard);
                    Some(parent_ref)
                }
                (ThreadKind::Worker, None) => {
                    return Err(command_error(
                        Reason::InvalidRequest,
                        "a worker thread needs a parent",
                    )
                    .into());
                }
                (ThreadKind::Bot, _) if bot_id.as_ref().and_then(|b| host.bot(b)).is_none() => {
                    return Err(command_error(Reason::BotNotFound, "bot not found").into());
                }
                _ => None,
            };
            engine.runtime_mode = start_runtime_mode(runtime_mode, parent_mode.as_ref());
            if inherited_plan
                && matches!(
                    interaction_mode,
                    Some(goat2_contracts::ProviderInteractionMode::Default)
                )
            {
                return Err(command_error(
                    Reason::NotAllowed,
                    "a Plan parent cannot start a Default child",
                )
                .into());
            }
            engine.interaction_mode = Some(interaction_mode.unwrap_or(if inherited_plan {
                goat2_contracts::ProviderInteractionMode::Plan
            } else {
                goat2_contracts::ProviderInteractionMode::Default
            }));
            if engine.interaction_mode != Some(goat2_contracts::ProviderInteractionMode::Default) {
                let support = host.inner.providers.instance_plan_mode_now(
                    &engine.provider_instance_id,
                    host.inner.opts.plan_mode_enabled,
                );
                if !support.supported {
                    return Err(command_error(
                        Reason::NotAllowed,
                        support
                            .reason
                            .as_deref()
                            .unwrap_or("the selected provider does not support Plan mode"),
                    )
                    .into());
                }
            }
            let new_thread = NewThread {
                kind,
                title,
                bot_id,
                parent: parent_ref.clone(),
                launched_by: None,
                side_chat_of,
                engine,
                project_id: project.as_ref().map(|(_, p)| p.id.clone()),
                bot_work_kind: None,
            };
            // In a project, created while the project is live, so it cannot interleave with that
            // project's delete (projects/service.rs while_live). Stage the workspace strategy on
            // the initial card so the first published card already carries `Preparing` (never
            // advertising workspace.root as effective_cwd) and a failed launch save creates no
            // orphan thread.
            let card = match &project {
                None => create_thread_with_workspace(
                    host,
                    None,
                    new_thread,
                    workspace_strategy.map(|s| (workspace_root.as_path(), s)),
                )
                .map_err(store_error)?,
                Some((projects, p)) => projects
                    .while_live(&p.id, |_| {
                        create_thread_with_workspace(
                            host,
                            None,
                            new_thread,
                            workspace_strategy.map(|s| (workspace_root.as_path(), s)),
                        )
                    })
                    .map_err(|e| Refused::from(crate::projects::frames::project_error(e)))?
                    .map_err(store_error)?,
            };
            if let Some(parent) = &parent_ref {
                record_child_started(host, parent, &card.id, text.clone().unwrap_or_default())?;
            }
            // A first message is its text, its attachments, its context records, or any combination.
            let text = match text {
                Some(text)
                    if !text.trim().is_empty()
                        || !attachments.is_empty()
                        || !context_records.is_empty() =>
                {
                    Some(text)
                }
                None if !attachments.is_empty() || !context_records.is_empty() => {
                    Some(String::new())
                }
                _ => None,
            };
            let mut bound = (Vec::new(), 0);
            // A new thread has no uploads of its own to mark, only drafts to bind.
            let mut marked = (Vec::new(), 0);
            if text.is_some()
                && let Some(refused) = resolve_attachments_in_place(
                    host,
                    &card.id,
                    &mut attachments,
                    &mut bound,
                    &mut marked,
                    &client_request_id,
                )
            {
                return Err(Refused::cached(*refused));
            }
            let key = (!bound.0.is_empty()).then(|| client_request_id.clone());
            let reply = match text {
                // The thread exists (and a child's start is in its parent's log) before this
                // send, so any refusal of it is replayed: a repeat must not start another thread
                // (P3-T review P2: a new actor checks the terminal UI hold first).
                Some(text) => send_input(
                    host,
                    &card.id,
                    NewInput {
                        caller_run: None,
                        from: InputSource::User,
                        created_by: None,
                        sender_thread_id: None,
                        creation_source: None,
                        kind: None,
                        source: None,
                        request_hash: None,
                        target_boundary: None,
                        text,
                        attachments,
                        context_records,
                        mode: None,
                        client_request_id,
                        model_override: None,
                    },
                )
                .await
                .map_err(Refused::cached),
                None => Ok(thread_value(&card.id)),
            };
            // Drafts this first input bound are settled with it (C5-36 review r1 P1 on
            // f4a969b03e): a refused start leaves its drafts free for the next one.
            if let Some(key) = key {
                settle_binding(host, &card.id, &bound, &key, reply.is_ok());
            }
            // The child slot stays reserved until its first input made it busy.
            drop(reservation);
            // P5-T: the first message's automatic title is requested in its own append by the
            // actor (actor.rs accept_with), for this first message and for one sent later.
            reply
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

#[allow(unused_variables)]
async fn execute_2(host: &Host, frame: Command, arrived: tokio::time::Instant) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        // P5-W A2b: one cleanup run now (v1 runNow), or the active one joined (lane WC). Without
        // `background` the answer is that run's report; with it, the run as soon as it is accepted.
        Command::RunStorageCleanup { background, .. } => {
            match Box::pin(crate::worktree::cleanup_run::run_command(host, background)).await {
                Ok((report, run)) => Ok(CommandValue {
                    storage_cleanup_report: report,
                    storage_cleanup_run: run.map(Box::new),
                    ..CommandValue::default()
                }),
                Err(e) => Err(Refused::passing(Reason::Internal, e)),
            }
        }
        // v1 respondPreview (worktree/cleanup_run.rs respond_and_publish): ignored while the
        // preview is off; seen starts the one-day wait and republishes, confirm removes now.
        Command::RespondWorktreeCleanupPreview {
            preview_id,
            response,
            background,
            ..
        } => {
            match Box::pin(crate::worktree::cleanup_run::respond_and_publish(
                host,
                preview_id.0.clone(),
                response,
                background,
            ))
            .await
            {
                Ok((report, run)) => Ok(CommandValue {
                    storage_cleanup_report: report,
                    storage_cleanup_run: run.map(Box::new),
                    ..CommandValue::default()
                }),
                Err(e) => Err(Refused::passing(Reason::Internal, e)),
            }
        }
        Command::GetThreadWorkspaceStatus { thread_id, .. } => {
            let status =
                crate::worktree::restore::get_thread_workspace_status(host, &thread_id).await;
            Ok(CommandValue {
                thread_workspace_status: Some(Box::new(status)),
                ..CommandValue::default()
            })
        }
        Command::ListWorktrees { .. } => Err(Refused::passing(
            Reason::NotAvailable,
            "storage cleanup is not available on this host yet",
        )),
        // P5-W A4: restore a thread's missing/cleaned worktree in place or start fresh (v1 ThreadWorkspaceService.restore).
        Command::RestoreThreadWorkspace {
            thread_id, mode, ..
        } => {
            use crate::worktree::restore::{RestoreErrorKind, restore_thread_workspace};
            use goat2_contracts::AgentSurfaceErrorCode as Code;
            match Box::pin(restore_thread_workspace(host, &thread_id, mode)).await {
                Ok(restored) => Ok(CommandValue {
                    thread_workspace_restore: Some(restored),
                    ..CommandValue::default()
                }),
                Err(err) => {
                    let code = match err.kind {
                        RestoreErrorKind::ThreadNotFound | RestoreErrorKind::ProjectUnavailable => {
                            Code::NotFound
                        }
                        RestoreErrorKind::NotAWorktreeThread
                        | RestoreErrorKind::RestartRequired => Code::FailedPrecondition,
                        RestoreErrorKind::Busy | RestoreErrorKind::SnapshotConflict => {
                            Code::Conflict
                        }
                        RestoreErrorKind::GitFailed
                        | RestoreErrorKind::SetupFailed
                        | RestoreErrorKind::VerifyFailed => Code::Internal,
                        RestoreErrorKind::Unavailable => Code::Unavailable,
                    };
                    let wire_error = CommandError {
                        code,
                        reason: err.wire_reason().to_string(),
                        message: err.message,
                        retryable: false,
                        details: None,
                    };
                    if err.passing {
                        Err(Refused::passing_error(wire_error))
                    } else {
                        Err(wire_error.into())
                    }
                }
            }
        }
        Command::RevertCheckpoint {
            thread_id,
            turn,
            restore_files,
            undo,
            ..
        } => {
            use crate::checkpoint::RestoreCheckpointError;
            use goat2_contracts::{AgentSurfaceErrorCode as Code, CheckpointRevertResult};

            let is_undo = undo == Some(true);
            let valid_args = (is_undo && turn.is_none()) || (!is_undo && turn.is_some());
            if !valid_args {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "Specify either a turn number or undo=true.",
                )
                .into());
            }

            let Some(card) = host.inner.store.card(&thread_id) else {
                return Err(command_error(Reason::ThreadNotFound, "thread not found").into());
            };

            let cwd = if restore_files {
                match crate::worktree::wiring::resolve_thread_cwd(&card).await {
                    Ok(path) => path,
                    Err(err) => {
                        return Err(Refused::passing(
                            Reason::NotAvailable,
                            format!(
                                "{err} Rewinding the conversation still works; only files are not restored."
                            ),
                        ));
                    }
                }
            } else {
                card.resolved_cwd().to_owned()
            };
            // The idle check below runs again under the restore's locks, so it must not touch the disk:
            // the folders it compares are made canonical here, bounded and off the workers (a folder
            // that never answers would otherwise park this worker; P0 2026-12-05).
            let canonical_cwd = if restore_files {
                let probe_cwd = cwd.clone();
                goat2_host_worktree::fs_gate::probe(cwd.clone(), move || {
                    std::fs::canonicalize(&probe_cwd)
                        .unwrap_or_else(|_| std::path::PathBuf::from(&probe_cwd))
                })
                .await
                .map_err(|err| {
                    Refused::passing_error(
                        goat2_host_ports::ws::remote_panel::validate::fs_gate_error(err),
                    )
                })?
            } else {
                std::path::PathBuf::from(&cwd)
            };
            // Every live folder is probed once here, bounded and off the workers: one that does not
            // answer is then known to the gate, so the idle check below (which resolves folders
            // again where it decides, under the restore's locks) answers at once for it instead of
            // waiting the probe bound.
            if restore_files {
                warm_thread_folders(host).await;
            }
            let check_idle = || -> Result<(), RestoreCheckpointError> {
                let Some(fresh) = host.inner.store.card(&thread_id) else {
                    return Err(RestoreCheckpointError::Busy(
                        "Thread is no longer available.".into(),
                    ));
                };
                if restore_files {
                    // Resolved again where it decides (bounded): a link retargeted since is caught.
                    let fresh_cwd =
                        crate::worktree::wiring::resolve_existing_thread_cwd(&fresh).map_err(
                            |err| {
                                RestoreCheckpointError::Unsupported(format!(
                                    "{err} Rewinding the conversation still works; only files are not restored."
                                ))
                            },
                        )?;
                    let fresh_canon = match canonical_blocking(std::path::Path::new(&fresh_cwd)) {
                        Ok(canonical) => canonical,
                        Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
                            return Err(RestoreCheckpointError::Unsupported(format!(
                                "{err} Rewinding the conversation still works; only files are not restored."
                            )));
                        }
                        Err(_) => std::path::PathBuf::from(&fresh_cwd),
                    };
                    if fresh_canon != canonical_cwd {
                        return Err(RestoreCheckpointError::Unsupported(
                            "Cannot restore files because this thread's workspace directory changed. Rewinding the conversation still works; only files are not restored."
                                .into(),
                        ));
                    }
                }
                if crate::worktree::restore::card_is_busy(host, &fresh) {
                    return Err(RestoreCheckpointError::Busy(
                        "Interrupt the current turn before reverting checkpoints.".into(),
                    ));
                }
                if restore_files && !cwd.trim().is_empty() {
                    for other in host.inner.store.cards() {
                        let folder = other.resolved_cwd();
                        if other.id == thread_id
                            || folder.trim().is_empty()
                            || !crate::worktree::restore::card_is_busy(host, &other)
                        {
                            continue;
                        }
                        // Resolved where it decides (bounded), as before the probes were bounded:
                        // a link retargeted onto this folder since is caught. One that does not
                        // answer may be this folder: fail closed.
                        let same = match canonical_blocking(std::path::Path::new(folder)) {
                            Ok(canonical) => canonical == canonical_cwd,
                            Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
                                return Err(RestoreCheckpointError::Busy(format!(
                                    "Another active thread's workspace folder ({folder}) is not responding, so this restore cannot tell whether it uses the same folder. Try again later."
                                )));
                            }
                            Err(_) => std::path::Path::new(folder) == canonical_cwd,
                        };
                        if same {
                            return Err(RestoreCheckpointError::Busy(
                                "Another active thread is using this workspace folder.".into(),
                            ));
                        }
                    }
                }
                Ok(())
            };
            if let Err(RestoreCheckpointError::Busy(message)) = check_idle() {
                return Err(Refused::passing_error(CommandError {
                    code: Code::Conflict,
                    reason: "busy".to_string(),
                    message,
                    retryable: false,
                    details: None,
                }));
            }

            if !restore_files {
                if is_undo {
                    if !host.inner.checkpoints.has_undo(&thread_id, &cwd).await {
                        return Err(Refused::passing(
                            Reason::NotAvailable,
                            "No revert undo snapshot is available for this thread.",
                        ));
                    }
                } else if let Some(target_turn) = turn
                    && target_turn > 0
                    && !host
                        .inner
                        .checkpoints
                        .has_checkpoint(&thread_id, &cwd, target_turn)
                        .await
                {
                    return Err(Refused::passing(
                        Reason::NotAvailable,
                        format!("No checkpoint found for turn {target_turn}."),
                    ));
                }
                return Ok(CommandValue {
                    checkpoint_revert: Some(CheckpointRevertResult {
                        thread_id,
                        reverted_to_turn: turn,
                        restored_files: false,
                        restored_commit: None,
                        undo_available: false,
                    }),
                    ..CommandValue::default()
                });
            }

            if cwd.trim().is_empty() {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "This thread has no workspace directory. Rewinding the conversation still works; only files are not restored.",
                ));
            }

            let expected_dir = card
                .workspace
                .as_ref()
                .and_then(|w| w.worktree_path.as_deref())
                .filter(|p| !p.trim().is_empty())
                .unwrap_or(&cwd);
            let restored = if is_undo {
                host.inner
                    .checkpoints
                    .undo_restore_checked(&thread_id, &cwd, expected_dir, check_idle)
                    .await
            } else {
                host.inner
                    .checkpoints
                    .restore_checkpoint_checked(
                        &thread_id,
                        &cwd,
                        expected_dir,
                        turn.expect("validated above"),
                        check_idle,
                    )
                    .await
            };
            match restored {
                Ok(restored) => Ok(CommandValue {
                    checkpoint_revert: Some(CheckpointRevertResult {
                        thread_id,
                        reverted_to_turn: turn,
                        restored_files: true,
                        restored_commit: Some(restored.commit),
                        undo_available: restored.undo_available,
                    }),
                    ..CommandValue::default()
                }),
                Err(RestoreCheckpointError::Busy(message)) => {
                    Err(Refused::passing_error(CommandError {
                        code: Code::Conflict,
                        reason: "busy".to_string(),
                        message,
                        retryable: false,
                        details: None,
                    }))
                }
                Err(RestoreCheckpointError::ThreadGone) => {
                    Err(command_error(Reason::ThreadNotFound, "thread not found").into())
                }
                Err(
                    err @ (RestoreCheckpointError::NotRepository
                    | RestoreCheckpointError::MissingCheckpoint(_)
                    | RestoreCheckpointError::MissingUndo(_)
                    | RestoreCheckpointError::Unsupported(_)),
                ) => Err(Refused::passing(Reason::NotAvailable, err.to_string())),
                Err(err @ (RestoreCheckpointError::Git(_) | RestoreCheckpointError::Io(_))) => {
                    Err(command_error(Reason::Internal, err.to_string()).into())
                }
            }
        }
        // C5-39 remove_worktree (P5-W, worktree/remove_host.rs): keyed. Refusals made before the
        // folder moved pass (a same-key retry runs again); an outcome after it is unknown and kept.
        frame @ Command::RemoveWorktree { .. } => {
            Box::pin(remove_worktree_command(host, frame, None)).await
        }
        // C5-36: a URL to PUT one attachment's bytes to (assets/uploads.rs). The thread's upload
        // record keeps the answer, so the same key replays it after a restart or once the command
        // cache let it go, also after the URL expired; other arguments under it are a conflict.
        Command::CreateAttachmentUploadUrl {
            client_request_id,
            thread_id,
            attachment,
            ..
        } => create_attachment_upload_boxed(host, client_request_id, thread_id, attachment).await,
        // R-D phones: reached only on a host that serves no phones (with phones the command path above makes it)
        // slice 4's host part serves cancel_phone_invite; until then it passes, so a resend runs again then
        // C5-38 / WL-101 / WL-201: answered above where crate::cua::status serves it (macOS,
        // Windows, and Linux); elsewhere it passes
        // C5-47: list_computer_use_apps is answered above as a reserved read; revoke_computer_use_app
        // is a keyed write for UI clients only (never exposed to MCP).
        Command::ListComputerUseApps { .. } => Err(Refused::passing(
            Reason::NotAvailable,
            "computer use apps are not available on this host",
        )),
        Command::ListDesktopApps { .. } => Err(Refused::passing(
            Reason::NotAvailable,
            "desktop apps listing is not available on this host",
        )),
        Command::NativeAppIconUrl { .. } => Err(Refused::passing(
            Reason::NotAvailable,
            "native app icons are not available on this host",
        )),
        Command::RevokeComputerUseApp { thread_id, app, .. } => {
            Box::pin(revoke_computer_use_app(host, thread_id, app)).await
        }
        Command::StopComputerUse { reason, .. } => {
            let reason_str = reason
                .as_deref()
                .unwrap_or(crate::cua::leases::EMERGENCY_STOP_ESC_REASON);
            let _ = host.emergency_stop_computer_use(reason_str).await;
            let state = host.inner.computer_use_state.borrow().clone();
            Ok(CommandValue {
                computer_use_state: Some(state),
                ..CommandValue::default()
            })
        }
        Command::ResumeComputerUse { .. } => {
            let _ = host.resume_computer_use_emergency_stop().await;
            let state = host.inner.computer_use_state.borrow().clone();
            Ok(CommandValue {
                computer_use_state: Some(state),
                ..CommandValue::default()
            })
        }
        Command::ComputerUsePermissions { .. } => Err(Refused::passing(
            Reason::NotAvailable,
            "computer use permissions are not available on this host",
        )),
        // create_phone_invite runs before this match (its QR is never kept for a replay)
        Command::CreatePhoneInvite { .. } => Err(Refused::passing(
            Reason::NotAvailable,
            "phones are not available on this host",
        )),
        Command::CancelPhoneInvite { invite_id, .. } => match host.inner.phones.get() {
            None => Err(Refused::passing(
                Reason::NotAvailable,
                "phones are not available on this host",
            )),
            Some(phones) => match phones.cancel_invite(&invite_id).await {
                Ok(()) => Ok(CommandValue::default()),
                Err(e) => Err(invite_refusal(e)),
            },
        },
        Command::AnswerPhonePairing {
            pairing_id, accept, ..
        } => match host.inner.phones.get() {
            None => Err(Refused::passing(
                Reason::NotAvailable,
                "phones are not available on this host",
            )),
            Some(phones) => {
                use crate::phones::AnswerError;
                // the phone's 200 names this machine: no accept before its identity is known
                let answered = if accept && crate::api::WsHost::this_machine(host).is_none() {
                    Err(AnswerError::NotAvailable)
                } else {
                    phones.answer(&pairing_id, accept).await
                };
                match answered {
                    Ok(()) => Ok(CommandValue::default()),
                    Err(AnswerError::NotFound) => Err(command_error(
                        Reason::PairingNotFound,
                        "no such phone pairing waits",
                    )
                    .into()),
                    Err(AnswerError::AlreadyAnswered) => Err(command_error(
                        Reason::AlreadyAnswered,
                        "the phone pairing was answered already",
                    )
                    .into()),
                    Err(AnswerError::Full) => Err(command_error(
                        Reason::PhonesFull,
                        "this machine lists the most phones it can",
                    )
                    .into()),
                    // nothing changed and the pairing still waits: a resend tries again
                    Err(AnswerError::NotSaved) => Err(Refused::passing(
                        Reason::PhonesNotSaved,
                        "the phone could not be saved; the pairing still waits",
                    )),
                    Err(AnswerError::NotAvailable) => Err(Refused::passing(
                        Reason::NotAvailable,
                        "this machine's identity is not known yet",
                    )),
                }
            }
        },
        // R-D phones slice 3b: fails toward revoking; the save failure is reported after
        Command::RemovePhones { phone_ids, .. } => match host.inner.phones.get() {
            None => Err(Refused::passing(
                Reason::NotAvailable,
                "phones are not available on this host",
            )),
            Some(phones) => match phones.remove(&phone_ids).await {
                Ok(()) => Ok(CommandValue::default()),
                Err(crate::phones::RemoveError::NotSaved) => Err(command_error(
                    Reason::PhonesNotSaved,
                    "the phones were removed, but the list could not be saved",
                )
                .into()),
                // passing: a resend asks again and gets the node's state then
                Err(crate::phones::RemoveError::NotRevokedAtNode) => Err(Refused::passing(
                    Reason::PhonesNotRevokedAtNode,
                    "the phones were removed here, but the Pen node has not taken the change yet",
                )),
            },
        },
        // C5-23: served by P3-F's files module on the connection (files/ws.rs, before this command
        // path); a caller that reaches here without one gets a passing refusal.
        Command::BrowseDirectory { .. } => Err(Refused::passing(
            Reason::NotAvailable,
            "browsing the host's folders is not available in this host build yet",
        )),
        Command::TerminalOpenTui {
            thread_id,
            cols,
            rows,
            ..
        } => {
            if let Some(problem) = crate::terminal::ws::grid_problem(cols, rows) {
                return Err(command_error(Reason::InvalidRequest, problem).into());
            }
            let info = ask(host, &thread_id, |reply| Msg::OpenTui((cols, rows), reply)).await?;
            Ok(CommandValue {
                thread_id: Some(thread_id),
                terminal: Some(crate::terminal::ws::summary(info)),
                ..Default::default()
            })
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

pub(crate) async fn remove_peer_thread_worktree(
    host: &Host,
    frame: Command,
    key: &str,
) -> CommandReply {
    Box::pin(remove_worktree_command(host, frame, Some(key)))
        .await
        .map_err(|refusal| refusal.error)
}

async fn remove_worktree_command(host: &Host, frame: Command, peer_key: Option<&str>) -> Executed {
    let Command::RemoveWorktree {
        client_request_id,
        path,
        thread_id,
        force,
        delete_branch,
        delete_unsaved_branch,
        ..
    } = frame
    else {
        return Err(command_error(Reason::InvalidRequest, "Expected remove_worktree").into());
    };
    use crate::worktree::remove_host::{
        RemoveRefusal, RemoveRequest, host_remove_worktree_keyed, host_remove_worktree_peer_keyed,
    };
    let args = serde_json::json!([
        path.as_ref().map(|p| p.as_str()),
        thread_id.as_ref().map(|t| t.as_str()),
        force,
        delete_branch,
        delete_unsaved_branch
    ])
    .to_string();
    use goat2_contracts::AgentSurfaceErrorCode as Code;
    let request = RemoveRequest {
        path: path.map(|p| std::path::PathBuf::from(p.as_str())),
        thread_id: thread_id.map(|t| t.as_str().to_string()),
        force: force.unwrap_or(false),
        delete_branch: delete_branch.unwrap_or(false),
        delete_unsaved_branch: delete_unsaved_branch.unwrap_or(false),
        cleanup: false,
        pending: None,
    };
    let refuse = |code: Code, reason: &str, message: String| Refused {
        error: CommandError {
            code,
            reason: reason.to_string(),
            message,
            retryable: false,
            details: None,
        },
        passing: true,
        reconcile_fork: false,
    };
    // Receipts (replay, pending before the move, outcome after) live in remove_host.rs.
    let removed = match peer_key {
        Some(key) => Box::pin(host_remove_worktree_peer_keyed(host, key, &args, &request)).await,
        None => {
            Box::pin(host_remove_worktree_keyed(
                host,
                &client_request_id,
                &args,
                &request,
            ))
            .await
        }
    };
    match removed {
        Ok(removal) => Ok(CommandValue {
            worktree_removal: Some(Box::new(removal)),
            ..CommandValue::default()
        }),
        Err(e @ RemoveRefusal::RemoteBranchDeletionUnsupported) => Err(refuse(
            Code::FailedPrecondition,
            "remote_branch_delete_unsupported",
            e.message().to_owned(),
        )),
        Err(RemoveRefusal::Conflict(m)) => {
            Err(command_error(Reason::IdempotencyConflict, m).into())
        }
        Err(RemoveRefusal::Busy(m)) => Err(refuse(Code::FailedPrecondition, "busy", m)),
        Err(RemoveRefusal::MainCheckout(m)) => {
            Err(refuse(Code::FailedPrecondition, "main_checkout", m))
        }
        Err(RemoveRefusal::ProjectFolder(m)) => {
            Err(refuse(Code::FailedPrecondition, "project_folder", m))
        }
        Err(RemoveRefusal::UnsavedWork(m)) => {
            Err(refuse(Code::FailedPrecondition, "unsaved_work", m))
        }
        Err(RemoveRefusal::InUse(m)) => Err(refuse(Code::Conflict, "in_use", m)),
        Err(RemoveRefusal::NotAWorktree(m)) => Err(refuse(Code::NotFound, "not_a_worktree", m)),
        Err(RemoveRefusal::Unavailable(m)) => Err(Refused::passing(Reason::NotAvailable, m)),
        // A GOAT 2 reason (v1 branchBlocker's default-branch refusal), passing.
        Err(RemoveRefusal::DefaultBranch(m)) => {
            Err(refuse(Code::FailedPrecondition, "default_branch", m))
        }
        Err(RemoveRefusal::Unknown(m)) => Err(command_error(Reason::UnknownOutcome, m).into()),
        // Only an MCP call of the Pool's main bot carries a brain deadline.
        Err(RemoveRefusal::BrainFenced(m)) => {
            Err(refuse(Code::FailedPrecondition, "brain_fenced", m))
        }
    }
}

#[allow(unused_variables)]
async fn execute_3(host: &Host, frame: Command, arrived: tokio::time::Instant) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        Command::SendInput {
            client_request_id,
            thread_id,
            text,
            mode,
            attachments,
            workspace_strategy,
            context_records,
            model_override,
            ..
        } => {
            let context_records = context_records.unwrap_or_default();
            if let Err(msg) = goat2_contracts::validate_composer_context_records(&context_records) {
                return Err(command_error(Reason::InvalidRequest, msg).into());
            }
            if let Some(bot) = crate::bot::registry::bot_of_thread(host, &thread_id)
                && bot.role == goat2_contracts::BotRole::Main
            {
                // Unreadable preferences (newer or corrupt file, deleted saved file) never block the main bot:
                // they cannot show a welcome in progress, and the web asks for a model before its first send.
                let prefs = host
                    .inner
                    .appearance
                    .read_preferences()
                    .inspect_err(|error| tracing::warn!(%error, "client preferences unreadable; main-bot send guard skipped"))
                    .ok();
                if prefs.is_some_and(|prefs| {
                    prefs.onboarding_started_at.is_some() || prefs.onboarding_completed_at.is_some()
                }) && crate::bot::registry::default_model_chosen_by_host(host, &bot)
                {
                    return Err(command_error(
                        Reason::NotAllowed,
                        "Choose a model for GOAT before sending your message.",
                    )
                    .into());
                }
            }
            // Bot model policy: a one-reply override is checked before anything is written; a
            // host with the policy off refuses it (never runs the thread's model in its place).
            if let Some(model_override) = &model_override {
                let card = store
                    .card(&thread_id)
                    .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
                use crate::bot::model_policy::{OverrideRefusal, admit_override, command_refusal};
                match admit_override(host, &card.engine.model_selection, model_override) {
                    Ok(()) => {}
                    Err(OverrideRefusal::Off) => {
                        return Err(command_error(
                            Reason::NotAvailable,
                            "this host does not run one-reply model overrides (bot model policy off)",
                        )
                        .into());
                    }
                    Err(OverrideRefusal::Invalid(why)) => {
                        return Err(command_error(Reason::InvalidRequest, why).into());
                    }
                    Err(OverrideRefusal::Unavailable(unavailable)) => {
                        return Err(Refused::passing_error(command_refusal(&unavailable)));
                    }
                }
            }
            if crate::bot::registry::bot_of_thread(host, &thread_id)
                .is_some_and(|b| b.archived_at.is_some())
            {
                return Err(command_error(
                    Reason::NotAllowed,
                    "this bot is archived; restore it before sending messages",
                )
                .into());
            }
            // P5-W: a strategy on a send chooses the workspace of a thread that has none and
            // no message yet (v1 message.dispatch defer_start: the workspace is prepared before
            // the run this message starts, Orchestrator.ts:6321). GOAT 2's workspace belongs to
            // the thread, so a later send cannot change it (change_thread_workspace does).
            if let Some(strategy) = workspace_strategy {
                let card = host
                    .inner
                    .store
                    .card(&thread_id)
                    .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
                let has_message = host
                    .inner
                    .store
                    .read_after(&thread_id, 0)
                    .map_err(store_error)?
                    .iter()
                    .any(|l| matches!(l.event, LogEvent::InputAccepted(_)));
                // A first send refused after its workspace was recorded (a hold, a fence) leaves
                // the workspace and no message: the same strategy again is that retry.
                let same_again = !has_message
                    && card.workspace.is_some()
                    && match crate::worktree::wiring::load_launch(
                        &host.inner.opts.data_dir,
                        &thread_id,
                    ) {
                        Ok(Some(launch)) => launch.strategy == strategy,
                        _ => {
                            card.workspace
                                == Some(crate::worktree::prepare::initial_workspace(
                                    std::path::Path::new(&card.engine.cwd),
                                    &strategy,
                                ))
                        }
                    };
                if (has_message || card.workspace.is_some()) && !same_again {
                    return Err(command_error(
                        Reason::NotAllowed,
                        "The workspace is chosen with a thread's first message; this thread already has one.",
                    )
                    .into());
                }
                if !same_again {
                    crate::worktree::wiring::record_workspace(host, &card, strategy)
                        .map_err(store_error)?;
                }
            }
            // (A refusal in here after the workspace was recorded is the case the same-strategy
            // retry above covers.)
            send_with_attachments(
                host,
                thread_id,
                text,
                mode,
                attachments.unwrap_or_default(),
                context_records,
                client_request_id,
                None,
                model_override,
            )
            .await
        }
        Command::StopThread { thread_id, .. } => {
            if let Some(run_id) = host.stop_pending_start(&thread_id).await {
                // Fire Msg::Stop without awaiting a reply so StopThread never deadlocks behind
                // `begin_run -> session.start_turn` while holding `command_lock`.
                let _ = host.send(
                    &thread_id,
                    Msg::Stop {
                        hold: true,
                        reply: None,
                    },
                );
                return Ok(CommandValue {
                    run_id: Some(run_id),
                    ..thread_value(&thread_id)
                });
            }
            let run_id = ask(host, &thread_id, |tx| Msg::Stop {
                hold: true,
                reply: Some(tx),
            })
            .await?;
            Ok(CommandValue {
                run_id,
                ..thread_value(&thread_id)
            })
        }
        Command::StopHeldTurn {
            thread_id,
            native_turn_id,
            ..
        } => {
            let outcome = host.stop_held_turn(&thread_id, &native_turn_id).await?;
            Ok(CommandValue {
                stop_held_turn_outcome: Some(outcome),
                ..thread_value(&thread_id)
            })
        }
        Command::GoalControl {
            thread_id, action, ..
        } => {
            let outcome = host.goal_control(&thread_id, action).await?;
            Ok(CommandValue {
                goal_control: Some(Box::new(outcome)),
                ..thread_value(&thread_id)
            })
        }
        // C5-12: each target fenced by its run; waits up to stop_agents_wait for the runs to end.
        Command::StopAgents {
            thread_id, targets, ..
        } => {
            let results = super::stop_agents::stop_agents(host, &thread_id, targets).await?;
            Ok(CommandValue {
                stop_agents: Some(results),
                ..thread_value(&thread_id)
            })
        }
        Command::ResumeQueue { thread_id, .. } => {
            if crate::bot::registry::bot_of_thread(host, &thread_id)
                .is_some_and(|b| b.archived_at.is_some())
            {
                return Err(command_error(
                    Reason::NotAllowed,
                    "this bot is archived; restore it before resuming its queue",
                )
                .into());
            }
            ask(host, &thread_id, Msg::ResumeQueue).await?;
            Ok(thread_value(&thread_id))
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

#[inline(never)]
async fn retire_stale_escalation(
    host: &Host,
    thread_id: &ThreadId,
    request_id: &RequestId,
) -> Result<(), Refused> {
    let expired = host.inner.store.fold(thread_id).is_some_and(|fold| {
        fold.open_requests
            .iter()
            .any(|request| request.request_id == *request_id && crate::bot::asks::expired(request))
    });
    let resolution = Resolution {
        request_id: request_id.clone(),
        outcome: if expired {
            goat2_contracts::RequestOutcome::Expired
        } else {
            goat2_contracts::RequestOutcome::Cancel
        },
        option_id: None,
        text: Some("The message policy changed or the approval expired.".into()),
        answers: None,
        answered_by: None,
    };
    ask(host, thread_id, |tx| Msg::ResolveEscalation(resolution, tx)).await?;
    crate::bot::escalation::remove(host, request_id)
        .map_err(|_| command_error(Reason::Internal, "could not remove stale approval"))?;
    Ok(())
}

#[inline(never)]
async fn resolve_escalation_request(
    host: &Host,
    thread_id: ThreadId,
    resolution: Resolution,
    local_person: bool,
) -> Executed {
    if !local_person {
        return Err(command_error(
            Reason::NotAllowed,
            "this approval requires a person in the local app",
        )
        .into());
    }
    let _approval_lock = crate::bot::escalation::transaction().await;
    let request_id = resolution.request_id.clone();
    let pending = crate::bot::escalation::load(host, &request_id).map_err(|_| {
        command_error(
            Reason::NotAllowed,
            "the pending escalation is unavailable or has expired",
        )
    })?;
    if pending.sender != thread_id {
        return Err(command_error(Reason::NotAllowed, "approval belongs to another thread").into());
    }
    if !matches!(
        resolution.outcome,
        goat2_contracts::RequestOutcome::Accept
            | goat2_contracts::RequestOutcome::Decline
            | goat2_contracts::RequestOutcome::Cancel
    ) {
        return Err(command_error(
            Reason::InvalidRequest,
            "choose approve or decline for this message",
        )
        .into());
    }
    let open = host.inner.store.fold(&thread_id).is_some_and(|fold| {
        fold.open_requests.iter().any(|request| {
            request.request_id == request_id
                && request.kind == goat2_contracts::RequestKind::Approval
                && request.origin == Some(goat2_contracts::RequestOrigin::Engine)
        })
    });
    if !open {
        return Err(command_error(Reason::NotAllowed, "this approval is no longer open").into());
    }
    if resolution.outcome == goat2_contracts::RequestOutcome::Accept {
        if !crate::bot::escalation::valid_now(host, &pending) {
            Box::pin(retire_stale_escalation(host, &thread_id, &request_id)).await?;
            return Err(command_error(
                Reason::NotAllowed,
                "the approved policy changed or the request expired; a new approval is required",
            )
            .into());
        }
        let input = super::actor::NewInput {
            caller_run: None,
            from: goat2_contracts::InputSource::System,
            created_by: Some(goat2_contracts::Actor::Agent),
            sender_thread_id: Some(pending.sender.clone()),
            creation_source: Some(goat2_contracts::CreationSource::Mcp),
            text: pending.text.clone(),
            attachments: Vec::new(),
            context_records: Vec::new(),
            mode: super::actor::agent_send_mode(pending.mode.clone()),
            client_request_id: format!("approved-escalation:{}", pending.digest),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            model_override: None,
        };
        let grant = crate::bot::escalation::grant(&pending.digest);
        let admitted = ask(host, &pending.recipient, |tx| {
            Msg::ApprovedInput(
                Box::new(super::actor::ApprovedDelivery {
                    input,
                    pending: Box::new(pending.clone()),
                    grant,
                }),
                tx,
            )
        })
        .await;
        if let Err(error) = admitted {
            if !crate::bot::escalation::valid_now(host, &pending) {
                Box::pin(retire_stale_escalation(host, &thread_id, &request_id)).await?;
                return Err(command_error(Reason::NotAllowed, "the approved policy changed or the request expired; a new approval is required").into());
            }
            return Err(error.into());
        }
    }
    ask(host, &thread_id, |tx| {
        Msg::ResolveEscalation(resolution, tx)
    })
    .await?;
    crate::bot::escalation::remove(host, &request_id).map_err(|_| {
        command_error(
            Reason::Internal,
            "approval resolved but pending message cleanup failed",
        )
    })?;
    Ok(CommandValue {
        request_id: Some(request_id),
        ..thread_value(&thread_id)
    })
}

#[allow(unused_variables)]
async fn execute_4(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
    local_person: bool,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        Command::ResolveRequest {
            thread_id,
            request_id,
            outcome,
            text,
            answers,
            option_id,
            ..
        } => {
            if crate::bot::escalation::is_request(&request_id) {
                let resolution = Resolution {
                    request_id,
                    outcome,
                    option_id,
                    text,
                    answers,
                    answered_by: None,
                };
                return Box::pin(resolve_escalation_request(
                    host,
                    thread_id,
                    resolution,
                    local_person,
                ))
                .await;
            }
            let resolution = Resolution {
                request_id: request_id.clone(),
                outcome,
                option_id,
                text,
                answers,
                answered_by: None,
            };
            ask(host, &thread_id, |tx| Msg::Resolve(resolution, tx)).await?;
            Ok(CommandValue {
                request_id: Some(request_id),
                ..thread_value(&thread_id)
            })
        }
        // P5-T: the settle / snooze frames (lane C C5-2c, v1 orchestrationV2.ts:2955-2993) run as
        // thread actions in the thread's actor.
        Command::SettleThread {
            thread_id,
            expected_latest_run_id,
            ..
        } => {
            organize(
                host,
                &thread_id,
                OrganizeOp::Settle {
                    settled_at: None,
                    expected_latest_run_id,
                },
            )
            .await
        }
        Command::UnsettleThread { thread_id, .. } => {
            organize(host, &thread_id, OrganizeOp::Unsettle).await
        }
        Command::SnoozeThread {
            thread_id,
            snoozed_until,
            ..
        } => organize(host, &thread_id, OrganizeOp::Snooze { snoozed_until }).await,
        Command::UnsnoozeThread { thread_id, .. } => {
            organize(host, &thread_id, OrganizeOp::Unsnooze).await
        }
        Command::SetAutoSettle {
            thread_id, enabled, ..
        } => organize(host, &thread_id, OrganizeOp::SetAutoSettle { enabled }).await,
        // P5-T: lane C C5-4 delete_thread, a person's delete (v1 thread.delete, ThreadDeletion.ts).
        Command::DeleteThread { thread_id, .. } => {
            let receipt = host.delete_thread_maybe_receipt(&thread_id).await?;
            Ok(CommandValue {
                thread_id: Some(thread_id),
                delete_receipt: receipt.map(|r| Box::new(r.to_wire())),
                ..CommandValue::default()
            })
        }
        Command::ListDeleteReceipts { .. } => {
            let receipts = host.list_active_delete_receipts().await?;
            Ok(CommandValue {
                delete_receipts: Some(Box::new(
                    receipts.into_iter().map(|r| r.to_wire()).collect(),
                )),
                ..CommandValue::default()
            })
        }
        Command::RestoreDeletedThread { receipt_id, .. } => {
            let card = host.restore_deleted_thread(&receipt_id).await?;
            Ok(thread_value(&card.id))
        }
        Command::PurgeDeleteReceipt { receipt_id, .. } => {
            host.purge_delete_receipt(&receipt_id).await?;
            Ok(CommandValue {
                purged_delete_receipt_id: Some(Box::new(receipt_id)),
                ..CommandValue::default()
            })
        }
        Command::PinThread {
            thread_id,
            order_key,
            ..
        } => {
            // v1 thread.pin also brings a settled thread back and ends a snooze (P5-T), decided
            // on the card it commits on (the auto-settle sweep may settle in between).
            change_on_card(host, &thread_id, |card| {
                // v1 Orchestrator.ts:2709-2727 refuses thread.pin on an archived thread.
                if card.archived_at.is_some() {
                    return Err(format!("Thread {} is archived.", card.id));
                }
                Ok(crate::thread_actions::pin_change(
                    card,
                    order_key.clone(),
                    crate::thread_actions::now_ms(),
                ))
            })
            .map_err(Refused::from)
        }
        Command::UnpinThread { thread_id, .. } => {
            let card = host
                .inner
                .store
                .card(&thread_id)
                .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
            // v1 Orchestrator.ts:3142-3148 clears both; a key set by a reorder while unpinned is
            // cleared too, so only a thread with neither is a no-op.
            if card.pinned_at.is_none() && card.pin_order_key.is_none() {
                Ok(thread_value(&thread_id))
            } else {
                change(
                    host,
                    &thread_id,
                    ThreadChanged {
                        pinned_at: Some(None),
                        pin_order_key: Some(None),
                        ..Default::default()
                    },
                )
                .map_err(Refused::from)
            }
        }
        Command::ReorderPinnedThread {
            thread_id,
            order_key,
            ..
        } => change(
            host,
            &thread_id,
            ThreadChanged {
                pin_order_key: Some(Some(order_key)),
                ..Default::default()
            },
        )
        .map_err(Refused::from),
        Command::ArchiveThread {
            thread_id,
            archived,
            ..
        } => archive_thread(host, &thread_id, archived).map_err(Refused::from),
        // P5-T: v1 thread.title.regenerate; the answer records the request (lane C C5-7).
        Command::RegenerateThreadTitle { thread_id, .. } => {
            host.regenerate_thread_title(&thread_id).await?;
            Ok(thread_value(&thread_id))
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

#[allow(unused_variables)]
async fn execute_5(host: &Host, frame: Command, arrived: tokio::time::Instant) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        Command::RenameThread {
            thread_id, title, ..
        } => change(
            host,
            &thread_id,
            ThreadChanged {
                title: Some(goat2_contracts::text::clamp_chars(
                    &title,
                    goat2_contracts::limits::CARD_TITLE_MAX_CHARS,
                )),
                // v1 titleRenamed: a person's title, which the automatic title never replaces.
                title_source: Some(Some(goat2_contracts::TitleSource::Person)),
                ..Default::default()
            },
        )
        .map_err(Refused::from),
        Command::ChangeThread {
            thread_id,
            model_selection,
            runtime_mode,
            interaction_mode,
            follow_up_mode,
            ..
        } => {
            let plan_requested = matches!(
                interaction_mode,
                Some(goat2_contracts::ProviderInteractionMode::Plan)
            );
            if host.inner.opts.plan_mode_enabled
                && (plan_requested
                    || (model_selection.is_some()
                        && interaction_mode.is_none()
                        && host.is_thread_in_plan_mode(&thread_id)))
            {
                let provider = model_selection
                    .as_ref()
                    .map(|s| s.instance_id.clone())
                    .or_else(|| {
                        store
                            .card(&thread_id)
                            .map(|card| card.engine.provider_instance_id)
                    });
                let support = provider.as_ref().map(|id| {
                    host.inner
                        .providers
                        .instance_plan_mode_now(id, host.inner.opts.plan_mode_enabled)
                });
                if support.as_ref().is_none_or(|support| !support.supported) {
                    return Err(command_error(
                        Reason::NotAllowed,
                        support
                            .as_ref()
                            .and_then(|support| support.reason.as_deref())
                            .unwrap_or("the selected provider does not support Plan mode"),
                    )
                    .into());
                }
            }
            // Bot model policy: options the picked model does not offer are refused before anything
            // changes (with the policy off they are dropped, as before).
            if let Some(selection) = &model_selection
                && let Some(card) = store.card(&thread_id)
                && let Err(unavailable) = crate::bot::model_policy::explicit_pick(
                    host,
                    selection,
                    selection.instance_id != card.engine.provider_instance_id,
                )
            {
                return Err(Refused::passing_error(
                    crate::bot::model_policy::command_refusal(&unavailable),
                ));
            }
            // Bot threads share one unified cross-provider switching path with `update_bot`
            // (unstarted move, idle handoff, deferred switch while running, option sanitization).
            if let Some(bot) = crate::bot::registry::bot_of_thread(host, &thread_id) {
                if bot.archived_at.is_some() {
                    return Err(command_error(
                        Reason::NotAllowed,
                        "this bot is archived; restore it before changing its settings",
                    )
                    .into());
                }
                // The bot's backup models must still fit its new model (consent is per provider),
                // checked before anything is written.
                if let Some(selection) = &model_selection
                    && let Err(why) = goat2_contracts::validate_approved_fallbacks(
                        selection,
                        &bot.approved_fallbacks,
                    )
                {
                    return Err(Refused::passing_error(command_error(
                        Reason::InvalidRequest,
                        crate::bot::commands::backups_refused(&why),
                    )));
                }
                if interaction_mode.is_some() {
                    change(
                        host,
                        &thread_id,
                        ThreadChanged {
                            interaction_mode: interaction_mode.clone(),
                            ..Default::default()
                        },
                    )?;
                    if let Some(desk) = host.cua_desk() {
                        desk.bump_live_frames();
                    }
                }
                let applied = match &model_selection {
                    Some(selection) => Some(
                        crate::bot::commands::apply_bot_model_selection(
                            host, &thread_id, selection,
                        )
                        .await
                        .map_err(Refused::from)?,
                    ),
                    None => None,
                };
                if runtime_mode.is_some() || follow_up_mode.is_some() {
                    let runtime_changed = runtime_mode.is_some();
                    change_maybe_serialized(
                        host,
                        &thread_id,
                        ThreadChanged {
                            runtime_mode,
                            follow_up_mode,
                            ..Default::default()
                        },
                    )
                    .await?;
                    if runtime_changed && let Some(desk) = host.cua_desk() {
                        desk.bump_live_frames();
                    }
                }
                if let Some(selection) = applied {
                    #[cfg(test)]
                    pause_test_memory(&format!("bot-profile-pause:{thread_id}")).await;
                    // The person's pick, even when it equals the host's own (no silent move).
                    crate::bot::registry::update_bot_selecting(host, &bot.bot_id, true, |b| {
                        b.default_model_selection = selection
                    })
                    .map_err(store_error)?;
                }
                return Ok(thread_value(&thread_id));
            }
            // G16: on a started thread, another instance's model is a provider move through a
            // context handoff, when both drivers support it; the thread's actor handles idle,
            // consecutive, and active-run switches and applies any accompanying runtime/follow-up
            // mode atomically before starting queued work.
            if let Some(selection) = &model_selection
                && provider_switch(host, &thread_id, selection)?
            {
                if interaction_mode.is_some() {
                    change(
                        host,
                        &thread_id,
                        ThreadChanged {
                            interaction_mode: interaction_mode.clone(),
                            ..Default::default()
                        },
                    )?;
                    if let Some(desk) = host.cua_desk() {
                        desk.bump_live_frames();
                    }
                }
                let runtime_changed = runtime_mode.is_some();
                let selection =
                    crate::bot::models::sanitize_selection_options(host, selection, true);
                ask(host, &thread_id, |reply| Msg::SwitchProvider {
                    selection: selection.clone(),
                    defer_if_busy: false,
                    runtime_mode,
                    follow_up_mode,
                    reply,
                })
                .await?;
                if runtime_changed && let Some(desk) = host.cua_desk() {
                    desk.bump_live_frames();
                }
                return Ok(thread_value(&thread_id));
            }
            let provider_instance_id = match &model_selection {
                Some(selection) => provider_change(host, &thread_id, selection)?,
                None => None,
            };
            let sanitized_selection = model_selection.as_ref().map(|selection| {
                crate::bot::models::sanitize_selection_options(
                    host,
                    selection,
                    provider_instance_id.is_some(),
                )
            });
            let moving = provider_instance_id
                .is_some()
                .then(|| sanitized_selection.clone())
                .flatten();
            let mode_changed = runtime_mode.is_some() || interaction_mode.is_some();
            let reply = change_maybe_serialized(
                host,
                &thread_id,
                ThreadChanged {
                    model_selection: sanitized_selection.clone(),
                    provider_instance_id,
                    runtime_mode,
                    interaction_mode,
                    follow_up_mode,
                    ..Default::default()
                },
            )
            .await;
            let reply = match (reply, moving) {
                // The store refuses a move once the thread has an input or a run: one landed
                // between the check above and this append. Answer as for a started thread.
                (Err(err), Some(selection)) => {
                    match provider_change(host, &thread_id, &selection) {
                        Err(refusal) => Err(refusal),
                        Ok(_) => Err(err),
                    }
                }
                (reply, _) => reply,
            }?;
            if mode_changed && let Some(desk) = host.cua_desk() {
                desk.bump_live_frames();
            }
            // The bot settings model picker changes the bot's own thread (provider wire, lane
            // P2-M): the profile's default model follows it.
            if let (Some(selection), Some(bot)) = (
                sanitized_selection,
                crate::bot::registry::bot_of_thread(host, &thread_id),
            ) {
                // The person's pick, even when it equals the host's own (no silent move).
                crate::bot::registry::update_bot_selecting(host, &bot.bot_id, true, |b| {
                    b.default_model_selection = selection
                })
                .map_err(store_error)?;
            }
            Ok(reply)
        }
        Command::EditQueued {
            thread_id,
            input_id,
            text,
            ..
        } => queue(host, &thread_id, QueueEdit::Edit { input_id, text }).await,
        Command::CancelQueued {
            thread_id,
            input_id,
            ..
        } => queue(host, &thread_id, QueueEdit::Cancel { input_id }).await,
        Command::ReorderQueued {
            thread_id,
            input_ids,
            ..
        } => queue(host, &thread_id, QueueEdit::Reorder { input_ids }).await,
        Command::PromoteToSteer {
            thread_id,
            input_id,
            ..
        } => queue(host, &thread_id, QueueEdit::PromoteToSteer { input_id }).await,
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

#[allow(unused_variables)]
async fn execute_6(host: &Host, frame: Command, arrived: tokio::time::Instant) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        Command::CreateBot {
            name,
            purpose,
            face,
            model_selection,
            approved_fallbacks,
            ..
        } => {
            if name.trim().is_empty() {
                return Err(command_error(Reason::InvalidRequest, "a bot needs a name").into());
            }
            if model_selection.model.trim().is_empty() {
                return Err(command_error(Reason::InvalidRequest, "a bot needs a model").into());
            }
            let wanted = model_selection.instance_id.to_string();
            match host.inner.providers.instance(&wanted) {
                None => {
                    return Err(command_error(
                        Reason::InvalidRequest,
                        format!("No provider instance {wanted}."),
                    )
                    .into());
                }
                Some(instance) if !instance.enabled => {
                    return Err(command_error(
                        Reason::InvalidRequest,
                        format!("provider {wanted} is turned off in settings"),
                    )
                    .into());
                }
                Some(_) => {}
            }
            if let Some(other) = host
                .inner
                .providers
                .model_elsewhere(&wanted, &model_selection.model)
            {
                let (to, theirs) = provider_names(host, &wanted, &other);
                return Err(command_error(
                    Reason::InvalidRequest,
                    format!(
                        "{} is a {theirs} model; pick a {to} model.",
                        model_selection.model
                    ),
                )
                .into());
            }
            let model_selection =
                crate::bot::model_policy::explicit_pick(host, &model_selection, false).map_err(
                    |u| Refused::passing_error(crate::bot::model_policy::command_refusal(&u)),
                )?;
            let approved_fallbacks = approved_fallbacks.unwrap_or_default();
            goat2_contracts::validate_approved_fallbacks(&model_selection, &approved_fallbacks)
                .map_err(|why| Refused::from(command_error(Reason::InvalidRequest, why)))?;
            let profile = crate::bot::registry::create_bot(
                host,
                name,
                purpose,
                face,
                model_selection,
                BotRole::Member,
            )
            .map_err(store_error)?;
            // Saved after the bot exists: a crash between leaves it without backups (it never
            // switches model by itself), never with an unchecked list.
            let profile = if approved_fallbacks.is_empty() {
                profile
            } else {
                crate::bot::registry::update_bot(host, &profile.bot_id, |b| {
                    b.approved_fallbacks = approved_fallbacks
                })
                .map_err(store_error)?
                .unwrap_or(profile)
            };
            // A bot created after the catalog was published gets its model resolved too.
            crate::bot::models::request(host);
            Ok(CommandValue {
                bot_id: Some(profile.bot_id.clone()),
                thread_id: Some(profile.session_thread_id.clone()),
                ..Default::default()
            })
        }
        Command::RefreshProviders {
            instance_id,
            cwd,
            refresh_models,
            ..
        } => {
            // Runs off the command lock (refresh_command). The refreshed list is published before the answer,
            // within REFRESH_ANSWER_WITHIN; a slower check shows as timed out and finishes later.
            // `refreshModels` reaches every probe this refresh starts (the named instance, or every
            // listed one), so a driver with a cached catalog reloads it.
            // A full refresh claims the initial probe once it holds the providers state (inside
            // refresh_for_command), so a refresh that answers without probing never claims it.
            let only = instance_id.map(|i| i.to_string());
            if let Some(cwd) = cwd {
                let id = only.as_deref().ok_or_else(|| {
                    provider_refusal_passing(crate::providers::ProviderRefusal::Invalid(
                        "A workspace refresh requires an instance id.".into(),
                    ))
                })?;
                host.inner
                    .providers
                    .refresh_workspace_for_command(
                        host,
                        id,
                        cwd,
                        arrived + host.inner.opts.refresh_answer_within,
                        arrived + host.inner.opts.refresh_busy_within,
                    )
                    .await
                    .map_err(provider_refusal_passing)?;
                return Ok(CommandValue::default());
            }
            let options = crate::engine::ProbeOptions::default()
                .with_refresh_models(refresh_models.unwrap_or(false));
            host.inner
                .providers
                .refresh_for_command(
                    host,
                    only.as_deref(),
                    options,
                    arrived + host.inner.opts.refresh_answer_within,
                    arrived + host.inner.opts.refresh_busy_within,
                )
                .await
                .map_err(provider_refusal_passing)?;
            Ok(CommandValue::default())
        }
        Command::SetProviderInstance {
            instance_id,
            driver,
            acp_agent_id,
            enabled,
            display_name,
            config,
            environment,
            ..
        } => {
            let id = instance_id.to_string();
            host.inner
                .providers
                .set_instance(
                    host,
                    crate::providers::ProviderInstance {
                        instance_id: id.clone(),
                        driver,
                        acp_agent_id,
                        enabled,
                        display_name,
                        ..Default::default()
                    },
                    &config,
                    &environment,
                )
                .map_err(provider_refusal)?;
            if enabled {
                let probing = host.clone();
                let task = tokio::spawn(async move {
                    let _ = probing.inner.providers.refresh(&probing, Some(&id)).await;
                });
                host.track(&task);
            }
            Ok(CommandValue::default())
        }
        Command::DeleteProviderInstance { instance_id, .. } => {
            host.inner
                .providers
                .delete_instance(host, instance_id.as_str())
                .map_err(provider_refusal)?;
            Ok(CommandValue::default())
        }
        Command::UpdateBot {
            bot_id,
            name,
            purpose,
            face,
            default_model_selection,
            instructions,
            exclude_shared_memory,
            capabilities,
            tools,
            approved_fallbacks,
            ..
        } => crate::bot::commands::update_bot_with_memory_isolation(
            host,
            &bot_id,
            crate::bot::commands::BotChange {
                name,
                purpose,
                face,
                default_model_selection,
                instructions,
                capabilities,
                tools,
                approved_fallbacks,
            },
            exclude_shared_memory,
        )
        .await
        .map_err(Refused::from),
        Command::ArchiveBot { bot_id, .. } => crate::bot::commands::archive_bot(host, &bot_id)
            .await
            .map_err(Refused::from),
        Command::RestoreBot { bot_id, .. } => crate::bot::commands::restore_bot(host, &bot_id)
            .await
            .map_err(Refused::from),
        Command::DeleteBot { bot_id, .. } => crate::bot::commands::delete_bot(host, &bot_id)
            .await
            .map_err(Refused::from),
        Command::ListBotProposals { .. } => crate::bot::proposals::list(host)
            .await
            .map_err(Refused::from),
        Command::ResolveBotProposal {
            proposal_id,
            accept,
            ..
        } => crate::bot::proposals::resolve(host, &proposal_id, accept)
            .await
            .map_err(Refused::from),
        Command::ListBotNotes { bot_id, .. } => crate::bot::commands::list_bot_notes(host, &bot_id)
            .await
            .map_err(Refused::from),
        Command::ListBotWork { bot_id, .. } => {
            if host.bot(&bot_id).is_none() {
                return Err(Refused::from(command_error(
                    Reason::BotNotFound,
                    "bot not found",
                )));
            }
            let rows = if crate::bot::watchdog::serves_rows(host) {
                crate::bot::watchdog::work_rows(host, &bot_id)
            } else {
                Vec::new()
            };
            Ok(CommandValue {
                bot_id: Some(bot_id.clone()),
                bot_work: Some(rows),
                ..Default::default()
            })
        }
        Command::WorkStallStop {
            thread_id,
            run_id,
            last_activity_at,
            ..
        } => {
            if !crate::bot::watchdog::serves_rows(host) {
                return Err(Refused::from(command_error(
                    Reason::NotAvailable,
                    "the bot work watchdog is not enabled",
                )));
            }
            if crate::bot::watchdog::stall_can_stop(host, &thread_id, &run_id, &last_activity_at) {
                #[cfg(test)]
                pause_stall_stop(&thread_id).await;
                let stopped = ask(host, &thread_id, |reply| Msg::StopStalled {
                    run_id,
                    last_activity_at,
                    reply,
                })
                .await?;
                if stopped.is_some() {
                    return Ok(CommandValue {
                        thread_id: Some(thread_id),
                        ..Default::default()
                    });
                }
            }
            Err(Refused::from(command_error(
                Reason::ThreadNotFound,
                "no tracked work of this thread is on that run",
            )))
        }
        Command::WorkStallWait {
            thread_id,
            run_id,
            last_activity_at,
            ..
        } => {
            if crate::bot::watchdog::stall_wait(host, &thread_id, &run_id, &last_activity_at) {
                Ok(CommandValue {
                    thread_id: Some(thread_id),
                    ..Default::default()
                })
            } else {
                Err(Refused::from(command_error(
                    Reason::ThreadNotFound,
                    "no tracked work of this thread is on that run",
                )))
            }
        }
        Command::WriteBotNotes {
            bot_id,
            text,
            expected_revision,
            ..
        } => crate::bot::commands::write_bot_notes(host, &bot_id, text, expected_revision)
            .await
            .map_err(Refused::from),
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

#[cfg(test)]
type StallStopHook = (
    goat2_contracts::ThreadId,
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);

#[cfg(test)]
pub(crate) static STALL_STOP_HOOK: std::sync::Mutex<Option<StallStopHook>> =
    std::sync::Mutex::new(None);

#[cfg(test)]
async fn pause_stall_stop(thread: &goat2_contracts::ThreadId) {
    let hook = {
        let mut slot = STALL_STOP_HOOK.lock().unwrap();
        if slot.as_ref().is_some_and(|(id, _, _)| id == thread) {
            slot.take()
        } else {
            None
        }
    };
    if let Some((_, entered, resume)) = hook {
        let _ = entered.send(());
        let _ = resume.await;
    }
}

#[allow(unused_variables)]
async fn execute_7(host: &Host, frame: Command, arrived: tokio::time::Instant) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        // Part 2 commands whose host module has not landed yet (provider install, sign-in and
        // ACP registry: lane E slice 2).
        Command::ProviderAuthStart {
            instance_id,
            method_id,
            ..
        } => {
            let state = host
                .inner
                .providers
                .auth_start(host, instance_id.as_str(), method_id)
                .await
                .map_err(provider_refusal_passing)?;
            Ok(CommandValue {
                auth_state: Some(state),
                ..Default::default()
            })
        }
        Command::ProviderAuthCancel {
            instance_id,
            flow_id,
            ..
        } => {
            let state = host
                .inner
                .providers
                .auth_cancel(host, instance_id.as_str(), &flow_id)
                .await
                .map_err(provider_refusal_passing)?;
            Ok(CommandValue {
                auth_state: Some(state),
                ..Default::default()
            })
        }
        Command::ProviderAuthLogout { instance_id, .. } => {
            if host
                .inner
                .providers
                .can_logout_instance(instance_id.as_str())
            {
                host.stop_sessions_for_instance(instance_id.as_str()).await;
            }
            let state = host
                .inner
                .providers
                .auth_logout(host, instance_id.as_str())
                .await
                .map_err(provider_refusal_passing)?;
            Ok(CommandValue {
                auth_state: Some(state),
                ..Default::default()
            })
        }
        Command::ProviderAuthRespond {
            instance_id,
            flow_id,
            interaction_id,
            response,
            ..
        } => {
            let state = host
                .inner
                .providers
                .auth_respond(
                    host,
                    instance_id.as_str(),
                    &flow_id,
                    &interaction_id,
                    response,
                )
                .await
                .map_err(provider_refusal_passing)?;
            Ok(CommandValue {
                auth_state: Some(state),
                ..Default::default()
            })
        }
        Command::ProviderInstallStart { instance_id, .. } => {
            let state = host
                .inner
                .providers
                .install_start(host, instance_id.as_str())
                .await
                .map_err(provider_refusal)?;
            Ok(CommandValue {
                install_state: Some(state),
                ..Default::default()
            })
        }
        Command::ProviderInstallCancel {
            instance_id,
            operation_id,
            ..
        } => {
            let state = host
                .inner
                .providers
                .install_cancel(host, instance_id.as_str(), &operation_id)
                .await
                .map_err(provider_refusal)?;
            Ok(CommandValue {
                install_state: Some(state),
                ..Default::default()
            })
        }
        Command::SearchAcpRegistry { query, limit, .. } => {
            let found = acp_registry(host)?
                .search(query, limit)
                .await
                .map_err(registry_refusal)?;
            Ok(CommandValue {
                registry_search: Some(found),
                ..Default::default()
            })
        }
        Command::PrepareAcpRegistryAgent { agent_id, .. } => {
            let prepared = acp_registry(host)?
                .prepare(agent_id)
                .await
                .map_err(registry_refusal)?;
            Ok(CommandValue {
                registry_prepare: Some(prepared),
                ..Default::default()
            })
        }
        Command::AcceptAcpRegistryUrlAuth {
            instance_id,
            elicitation_id,
            ..
        } => Ok(CommandValue {
            accepted: Some(accept_url_auth(host, &instance_id, &elicitation_id).await),
            ..Default::default()
        }),
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

#[allow(unused_variables)]
async fn execute_8(
    host: &Host,
    frame: Command,
    arrived: tokio::time::Instant,
    restrict_workspace: bool,
) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        // C5-27: with runId, that run's item (request_not_found if it has none, never another
        // run's); without it, the newest with the id (older clients).
        Command::GetTurnItem {
            thread_id,
            item_id,
            run_id,
            ..
        } => get_turn_item(host, &thread_id, &item_id, run_id.as_ref())
            .await
            .map_err(Into::into),
        // P3-R asset service: a URL for one of the thread's kept files (html-render, McpApp).
        Command::CreateAssetUrl {
            thread_id,
            attachment_id,
            ..
        } => {
            use crate::assets::{AssetError, AssetSource};
            let assets = host.inner.assets.clone();
            let thread_known = host.inner.store.card(&thread_id).is_some();
            if !thread_known {
                return Err(command_error(Reason::ThreadNotFound, "thread not found").into());
            }
            let minted = tokio::task::spawn_blocking(move || {
                assets.mint(AssetSource::ThreadBlob {
                    thread_id,
                    attachment_id,
                })
            })
            .await
            .map_err(|_| command_error(Reason::Internal, "the asset could not be prepared"))?;
            match minted {
                Ok(url) => Ok(CommandValue {
                    asset_url: Some(url),
                    ..Default::default()
                }),
                Err(AssetError::NotFound | AssetError::InvalidId) => Err(command_error(
                    Reason::AttachmentNotFound,
                    "this attachment is no longer available",
                )
                .into()),
                Err(_) => {
                    Err(command_error(Reason::Internal, "the asset could not be prepared").into())
                }
            }
        }
        Command::MarkRead { thread_id, seq, .. } => {
            crate::bot::commands::mark_read(host, &thread_id, seq).map_err(Refused::from)
        }
        Command::RetryThread {
            thread_id,
            skip_setup,
            expected_run_id,
            ..
        } => {
            ask(host, &thread_id, |reply| {
                Msg::RetryPreparation(skip_setup.unwrap_or(false), expected_run_id, reply)
            })
            .await?;
            Ok(thread_value(&thread_id))
        }
        // Person-only: reachable from an authenticated UI/WS connection alone. No MCP op builds
        // this frame, peers never forward it (no `machine`; goat2-host-peer rpc allowlist), and a
        // paired phone's scope policy does not admit it.
        Command::ApproveWorktreeScript {
            thread_id,
            expected_run_id,
            expected_digest,
            ..
        } => {
            ask(host, &thread_id, |reply| {
                Msg::ApproveWorktreeScript(expected_run_id, expected_digest, reply)
            })
            .await?;
            Ok(thread_value(&thread_id))
        }
        Command::CloneProject {
            client_request_id,
            remote_url,
            destination_path,
            title,
            protocol,
            ..
        } => {
            let started = host
                .start_project_clone(crate::projects::StartProjectCloneRequest {
                    client_request_id,
                    remote_url,
                    destination_path,
                    title,
                    protocol,
                })
                .map_err(Refused::from)?;
            Ok(CommandValue {
                project_clone_started: Some(Box::new(started)),
                ..Default::default()
            })
        }
        Command::CancelProjectClone { clone_id, .. } => {
            let action = host.cancel_project_clone(&clone_id).await;
            Ok(CommandValue {
                project_clone_action: Some(action),
                ..Default::default()
            })
        }
        Command::ChangeThreadWorkspace {
            thread_id,
            workspace_strategy,
            expected_worktree_path,
            expected_branch,
            ..
        } => {
            change_thread_workspace(
                host,
                &thread_id,
                workspace_strategy,
                expected_worktree_path,
                expected_branch,
                restrict_workspace,
            )
            .await
        }
        frame @ Command::HandoffWorktree { .. } => {
            crate::mcp::part5_ops::box_person_worktree_handoff(host, frame)
                .await
                .map_err(Refused::passing_error)
        }
        // C5-15 project commands for the UI (lane P5-P), over the projects module on a blocking thread.
        Command::CreateProject { .. }
        | Command::UpdateProject { .. }
        | Command::DeleteProject { .. }
        | Command::OpenProjectFolder { .. } => project_frame(host, &frame).await,
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

#[allow(unused_variables)]
async fn execute_9(host: &Host, frame: Command, arrived: tokio::time::Instant) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        Command::ClientSettingsUpdate { patch, .. } => {
            let value = WsHost::update_client_preferences(host, patch).map_err(Refused::from)?;
            Ok(CommandValue {
                onboarding_started_at: value.onboarding_started_at,
                onboarding_completed_at: value.onboarding_completed_at,
                default_model_selection: value.default_model_selection,
                main_bot_model_chosen_by_person: WsHost::main_bot_model_chosen_by_person(host),
                ..CommandValue::default()
            })
        }
        // docs/structure/71 I-2: absent fields stay; the change is saved before it is published to
        // subscribe_settings, which carries the new value (the answer has none).
        Command::UpdateSettings {
            goat_bot_alerts,
            new_worktrees_start_from_origin,
            text_generation_model_selection,
            source_control_writing_style,
            github_account_choices,
            github_account_choice_patch,
            source_control_custom_instructions,
            follow_change_request_templates,
            thread_title_instructions,
            disabled_global_skills,
            agent_tool_listing,
            enable_agent_theme_writes,
            disabled_built_in_skills,
            storage_cleanup,
            worktree_cleanup,
            snooze_presets,
            snooze_limited_threads,
            auto_resume_limited_threads,
            sidebar_auto_settle_on_merge,
            sidebar_auto_settle_keep_pull_requests,
            keep_awake_while_agents_work,
            lan_connections,
            automatic_runtime_updates,
            automatic_server_updates,
            computer_use_enabled,
            cua_strict_input_guards,
            show_agent_cursor,
            cursor_name_label,
            cursor_window_border,
            memory_enabled,
            memory_sync_enabled,
            memory_episodic_retention,
            memory_dream_enabled,
            memory_dream_require_l1_approval,
            memory_semantic_enabled,
            automatic_git_fetch_interval,
            provider_order,
            ..
        } => {
            if github_account_choices.is_some() && github_account_choice_patch.is_some() {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "Choose one GitHub account update form.",
                )
                .into());
            }
            let github_account_choice_patch = if let Some(patch) = github_account_choice_patch {
                if patch.len() != 1 {
                    return Err(command_error(
                        Reason::InvalidRequest,
                        "Choose exactly one GitHub account host.",
                    )
                    .into());
                }
                let (host, login) = patch.into_iter().next().expect("one host");
                let host =
                    crate::forge::cli_credentials::normalize_host(&host).ok_or_else(|| {
                        command_error(Reason::InvalidRequest, "Invalid GitHub account host.")
                    })?;
                Some((host, login))
            } else {
                None
            };
            let github_account_choices = if let Some(choices) = github_account_choices {
                let mut normalized = std::collections::BTreeMap::new();
                for (host, login) in choices {
                    let host =
                        crate::forge::cli_credentials::normalize_host(&host).ok_or_else(|| {
                            command_error(Reason::InvalidRequest, "Invalid GitHub account host.")
                        })?;
                    if normalized.insert(host, login).is_some() {
                        return Err(command_error(
                            Reason::InvalidRequest,
                            "Duplicate GitHub account host.",
                        )
                        .into());
                    }
                }
                Some(normalized)
            } else {
                None
            };
            let mut next_memory_settings = None;
            let mut prev_auto_settle_on_merge = false;
            // P0-01.8 (v1 #3973): turning memory off waits (bounded) for provider writes that
            // carry memory to finish and holds new ones until the change is stored and the
            // memory policy generation moved, so none gathered before it is written after it.
            // A write admitted before that does not finish in time refuses the change: going on
            // unfenced could let it deliver memory after memory was reported off.
            let memory_fence = if memory_enabled == Some(false) {
                match host.inner.memory.send_fence_pause().await {
                    Some(fence) => {
                        // Every frozen session block built so far is revoked durably before the
                        // setting is stored (never reused for a resumed session, also after a
                        // restart); when that cannot be recorded the change is refused.
                        if let Err(why) = host.inner.memory.revoke_frozen_memory() {
                            return Err(command_error(
                                Reason::NotAllowed,
                                format!("Memory was not turned off: {why}. Try again."),
                            )
                            .into());
                        }
                        Some(fence)
                    }
                    None => {
                        return Err(command_error(
                            Reason::NotAllowed,
                            "Memory was not turned off: a provider write that carries memory is still in progress. Try again.",
                        )
                        .into());
                    }
                }
            } else {
                None
            };
            host.inner
                .settings
                .update(|s| {
                    prev_auto_settle_on_merge = s.sidebar_auto_settle_on_merge;
                    if let Some(mode) = goat_bot_alerts {
                        s.goat_bot_alerts = mode.into();
                    }
                    if let Some(on) = new_worktrees_start_from_origin {
                        s.new_worktrees_start_from_origin = on;
                    }
                    if let Some(selection) = text_generation_model_selection {
                        s.text_generation_model_selection = selection;
                    }
                    if let Some(style) = source_control_writing_style {
                        s.source_control_writing_style = style;
                    }
                    if let Some(choices) = github_account_choices {
                        s.github_account_choices = choices;
                    }
                    if let Some((host, login)) = github_account_choice_patch {
                        if let Some(login) = login {
                            s.github_account_choices.insert(host, login);
                        } else {
                            s.github_account_choices.remove(&host);
                        }
                    }
                    if let Some(instructions) = source_control_custom_instructions {
                        s.source_control_custom_instructions = instructions;
                    }
                    if let Some(follow) = follow_change_request_templates {
                        s.follow_change_request_templates = follow;
                    }
                    if let Some(text) = thread_title_instructions {
                        s.thread_title_instructions = text;
                    }
                    if let Some(disabled) = disabled_global_skills {
                        s.disabled_global_skills = disabled;
                    }
                    if let Some(listing) = agent_tool_listing {
                        s.agent_tool_listing = listing;
                    }
                    if let Some(on) = enable_agent_theme_writes {
                        s.enable_agent_theme_writes = on;
                    }
                    if let Some(disabled) = disabled_built_in_skills {
                        s.disabled_built_in_skills = disabled;
                    }
                    // goat-si/goat#4257: a person's setting; this UI-socket frame is the only way to
                    // change it. The frame decoder already refused a malformed list.
                    if let Some(order) = provider_order {
                        s.provider_order = order;
                    }
                    if let Some(patch) = storage_cleanup {
                        patch.apply(&mut s.storage_cleanup);
                    }
                    if let Some(patch) = worktree_cleanup {
                        use goat2_contracts::storage_cleanup::{
                            WorktreeCleanup, WorktreeCleanupPatch, WorktreeCleanupRules,
                        };
                        s.worktree_cleanup = match patch {
                            None => None,
                            Some(WorktreeCleanupPatch::Off) => Some(WorktreeCleanup::Off),
                            Some(WorktreeCleanupPatch::Custom { rules }) => {
                                let mut current = match s.worktree_cleanup.take() {
                                    Some(WorktreeCleanup::Custom { rules }) => rules,
                                    _ => WorktreeCleanupRules::from(&s.storage_cleanup),
                                };
                                rules.apply(&mut current);
                                Some(WorktreeCleanup::Custom { rules: current })
                            }
                        };
                    }
                    // C5-32: snooze presets and usage-limit snooze settings (v1 SnoozeSettingsPatchFields).
                    if let Some(presets) = snooze_presets {
                        s.snooze_presets = presets.into_iter().map(Into::into).collect();
                    }
                    if let Some(on) = snooze_limited_threads {
                        s.snooze_limited_threads = on;
                    }
                    if let Some(on) = auto_resume_limited_threads {
                        s.auto_resume_limited_threads = on;
                    }
                    if let Some(on) = sidebar_auto_settle_on_merge {
                        s.sidebar_auto_settle_on_merge = on;
                    }
                    if let Some(on) = sidebar_auto_settle_keep_pull_requests {
                        s.sidebar_auto_settle_keep_pull_requests = on;
                    }
                    // C5-35: a person's setting; this UI-socket frame is the only way to change it.
                    if let Some(on) = keep_awake_while_agents_work {
                        s.keep_awake_while_agents_work = on;
                    }
                    // docs/design/pen-lan-off.md: a person's setting; the Pen service applies it with direct.set.
                    if let Some(on) = lan_connections {
                        s.lan_connections = Some(on);
                    }
                    // S2/S3: person's settings; this UI-socket frame (and `goat2 settings`) set them.
                    if let Some(on) = automatic_runtime_updates {
                        s.automatic_runtime_updates = on;
                    }
                    if let Some(on) = automatic_server_updates {
                        s.automatic_server_updates = on;
                    }
                    // Computer Use master toggle (default true; persisted in settings.json).
                    if let Some(on) = computer_use_enabled {
                        s.computer_use_enabled = on;
                    }
                    // Strict computer-use input guards toggle (`DF-411`, default true).
                    if let Some(on) = cua_strict_input_guards {
                        s.cua_strict_input_guards = on;
                    }
                    if let Some(on) = show_agent_cursor {
                        s.show_agent_cursor = on;
                    }
                    if let Some(label) = cursor_name_label {
                        s.cursor_name_label = label;
                    }
                    if let Some(on) = cursor_window_border {
                        s.cursor_window_border = on;
                    }
                    if let Some(on) = memory_enabled {
                        s.memory_enabled = on;
                    }
                    if let Some(on) = memory_sync_enabled {
                        s.memory_sync_enabled = on;
                    }
                    if let Some(retention) = memory_episodic_retention {
                        s.memory_episodic_retention = retention;
                    }
                    if let Some(on) = memory_dream_enabled {
                        s.memory_dream_enabled = on;
                    }
                    if let Some(on) = memory_dream_require_l1_approval {
                        s.memory_dream_require_l1_approval = on;
                    }
                    if let Some(on) = memory_semantic_enabled {
                        s.memory_semantic_enabled = on;
                    }
                    if let Some(ms) = automatic_git_fetch_interval {
                        s.automatic_git_fetch_interval = ms;
                    }
                    next_memory_settings = Some((
                        s.memory_enabled,
                        s.memory_sync_enabled,
                        s.memory_episodic_retention,
                        s.memory_dream_enabled,
                        s.memory_dream_require_l1_approval,
                        s.memory_semantic_enabled,
                    ));
                })
                .map_err(|why| command_error(Reason::NotAllowed, why))?;
            if !prev_auto_settle_on_merge && sidebar_auto_settle_on_merge == Some(true) {
                let sweep_host = host.clone();
                let task = tokio::spawn(async move {
                    let _ = crate::thread_actions::timers::sweep(
                        &sweep_host,
                        sweep_host.inner.opts.auto_settle_after,
                    )
                    .await;
                });
                host.track(&task);
            }
            if let Some((mem_on, sync_on, retention, dream_on, l1_approval, sem_on)) =
                next_memory_settings
            {
                host.inner.memory.update_settings_v2(
                    mem_on,
                    sync_on,
                    retention,
                    dream_on,
                    l1_approval,
                    sem_on,
                );
            }
            if let Some(ms) = automatic_git_fetch_interval {
                host.inner.forge.set_automatic_git_fetch_interval(ms);
            }
            // P0-01.8: the policy moved; outside the fence, each live session that carries the
            // withdrawn memory drops the engine's own copy of it (its actor's task, bounded). The
            // command answers now and never waits for an engine.
            drop(memory_fence);
            if memory_enabled == Some(false) {
                host.withdraw_live_memory(None);
            }
            Ok(CommandValue::default())
        }
        Command::UpsertMcpServer { name, server, .. } => {
            let mcp_servers = match &host.inner.mcp_servers {
                Ok(store) => store.clone(),
                Err(why) => return Err(command_error(Reason::NotAvailable, why.clone()).into()),
            };
            let inner = host.inner.clone();
            let config = tokio::task::spawn_blocking(move || {
                mcp_servers.upsert(&inner.settings, &name, server)
            })
            .await
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?
            .map_err(mcp_server_refusal)?;
            Ok(CommandValue {
                mcp_server: Some(config),
                ..Default::default()
            })
        }
        Command::RemoveMcpServer { name, .. } => {
            let mcp_servers = match &host.inner.mcp_servers {
                Ok(store) => store.clone(),
                Err(why) => return Err(command_error(Reason::NotAvailable, why.clone()).into()),
            };
            let inner = host.inner.clone();
            tokio::task::spawn_blocking(move || mcp_servers.remove(&inner.settings, &name))
                .await
                .map_err(|e| command_error(Reason::Internal, e.to_string()))?
                .map_err(mcp_server_refusal)?;
            Ok(CommandValue::default())
        }
        Command::RescanGlobalSkills {
            thread_id,
            cwd,
            include_built_in,
            ..
        } => {
            let skills = host.inner.skills.clone();
            let settings = host.inner.settings.get();
            let home_dir = host.inner.opts.skills_home_dir.clone();
            let resolved_cwd = thread_id
                .as_ref()
                .and_then(|tid| host.inner.store.card(tid))
                .and_then(|card| {
                    (!card.resolved_cwd().is_empty())
                        .then(|| std::path::PathBuf::from(card.resolved_cwd()))
                })
                .or_else(|| {
                    cwd.as_deref()
                        .map(str::trim)
                        .filter(|p| !p.is_empty())
                        .map(std::path::PathBuf::from)
                        .filter(|p| p.is_absolute())
                });
            let include_built_in = include_built_in == Some(true);
            let inventory = tokio::task::spawn_blocking(move || {
                skills.list_unified(&crate::skills::SkillListOptions {
                    disabled_global_skills: &settings.disabled_global_skills,
                    disabled_built_in_skills: &settings.disabled_built_in_skills,
                    cwd: resolved_cwd.as_deref(),
                    home_dir: home_dir.as_deref(),
                    include_built_in,
                })
            })
            .await
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
            Ok(CommandValue {
                global_skills: Some(inventory),
                ..Default::default()
            })
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

/// The source-control text options of a git action: saved writing style, custom instructions and
/// template opt-in, whether the selected text writer is Claude (CLAUDE.md is then read), and for a
/// PR the thread's redacted context (GOAT 1 GitManager.ts:475-525).
async fn git_text_options(
    host: &Host,
    thread_id: Option<&ThreadId>,
    action: goat2_contracts::GitStackedAction,
) -> crate::forge::git_actions::GitTextOptions {
    let settings = host.inner.settings.get();
    let claude_writer = host
        .inner
        .providers
        .factory_for_start(
            settings
                .text_generation_model_selection
                .instance_id
                .as_str(),
        )
        .is_ok_and(|(_, _, driver)| driver == "claudeAgent");
    let thread_context = match thread_id {
        Some(id)
            if matches!(
                action,
                goat2_contracts::GitStackedAction::CreatePr
                    | goat2_contracts::GitStackedAction::CommitPushPr
            ) =>
        {
            crate::git_text::thread_context(host, id).await
        }
        _ => None,
    };
    crate::forge::git_actions::GitTextOptions {
        style: settings.source_control_writing_style,
        custom_instructions: settings.source_control_custom_instructions,
        follow_templates: settings.follow_change_request_templates,
        thread_context,
        claude_writer,
        ..Default::default()
    }
}

/// Isolated partition for [Command::GitRunAction] so its deep git-action future chain does not
/// share [execute_10]'s debug stack frame on 2 MiB Linux test threads.
async fn execute_14(host: &Host, frame: Command) -> Executed {
    match frame {
        Command::GitRunAction {
            cwd,
            action,
            commit_message,
            feature_branch,
            branch_name,
            file_paths,
            pr_title,
            pr_body,
            pr_base_branch,
            pr_draft,
            thread_id,
            cwd_only_intent,
            ..
        } => {
            if thread_id.is_none() && cwd_only_intent.is_none() {
                return Err(Refused::passing_error(command_error(
                    Reason::NotAllowed,
                    "Git writes require a thread or explicit cwd-only intent.",
                )));
            }
            let cwd_path = std::path::PathBuf::from(cwd.as_str());
            if let Err(err) = crate::forge::ws::validate_cwd_and_thread(
                host,
                cwd_path.clone(),
                thread_id.as_ref(),
            )
            .await
            {
                return Err(Refused::passing_error(err));
            }
            if !crate::forge::git_actions::progress::admission_allowed() {
                return Err(Refused::passing_error(command_error(
                    Reason::NotAllowed,
                    "peer authorization revoked before command admission",
                )));
            }
            let input = crate::forge::git_actions::StackedActionInput {
                cwd: cwd_path.clone(),
                action,
                commit_message,
                feature_branch: feature_branch == Some(true),
                branch_name,
                file_paths,
                pr_title,
                pr_body,
                pr_base_branch,
                pr_draft: pr_draft == Some(true),
            };
            let record_root = if thread_id.is_some() {
                Some(
                    host.inner
                        .forge
                        .git_worktree_root(&cwd_path)
                        .await
                        .map_err(|e| {
                            Refused::passing_error(crate::forge::ws::map_forge_error(e))
                        })?,
                )
            } else {
                None
            };
            let record_cwd =
                matching_thread_checkout(host, thread_id.as_ref(), record_root.as_deref()).await;
            let repo_lock = host
                .inner
                .forge
                .git_repository_lock(&cwd_path)
                .await
                .map_err(|e| Refused::passing_error(crate::forge::ws::map_forge_error(e)))?;
            let repo_guard = match repo_lock {
                Some(lock) => Some(lock.lock_owned().await),
                None => None,
            };
            let options = git_text_options(host, thread_id.as_ref(), action).await;
            match Box::pin(host.inner.forge.git_run_action_guarded(
                input,
                thread_id.clone(),
                &options,
                repo_guard.as_ref(),
            ))
            .await
            {
                Ok(result) => {
                    if result.branch.status == goat2_contracts::GitBranchStepStatus::Created
                        && let Some(branch) = result.branch.name.as_deref()
                    {
                        record_git_branch(host, thread_id.as_ref(), record_cwd.as_ref(), branch)
                            .await
                            .map_err(store_error)?;
                    }
                    if result.pr.summary.is_some()
                        && let Some(ref tid) = thread_id
                    {
                        host.refresh_pr_card(tid);
                    }
                    Ok(CommandValue {
                        git_action: Some(Box::new(result)),
                        ..Default::default()
                    })
                }
                Err(err) => {
                    if let Some(branch) = err
                        .completed
                        .as_ref()
                        .and_then(|details| details.get("completed"))
                        .and_then(|completed| completed.get("branch"))
                        .and_then(|branch| {
                            serde_json::from_value::<goat2_contracts::GitBranchStep>(branch.clone())
                                .ok()
                        })
                        && branch.status == goat2_contracts::GitBranchStepStatus::Created
                        && let Some(name) = branch.name.as_deref()
                        && let Err(store_err) =
                            record_git_branch(host, thread_id.as_ref(), record_cwd.as_ref(), name)
                                .await
                    {
                        tracing::error!(error = %store_err, "failed to record branch after partial git action");
                    }
                    let mutated = err.mutated;
                    let wire = crate::forge::ws::map_git_action_error(err);
                    if mutated {
                        Err(wire.into())
                    } else {
                        Err(Refused::passing_error(wire))
                    }
                }
            }
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

#[allow(unused_variables)]
async fn execute_10(host: &Host, frame: Command, arrived: tokio::time::Instant) -> Executed {
    let store = host.inner.store.clone();
    match frame {
        Command::RemoveGlobalSkill { name, .. } => {
            let skills = host.inner.skills.clone();
            let target = name.clone();
            tokio::task::spawn_blocking(move || skills.remove(&target))
                .await
                .map_err(|e| command_error(Reason::Internal, e.to_string()))?
                .map_err(global_skill_refusal)?;
            // Best-effort: prune the removed skill name from disabled_global_skills if present.
            let _ = host.inner.settings.update(|s| {
                s.disabled_global_skills.retain(|entry| entry != &name);
            });
            let skills = host.inner.skills.clone();
            let settings = host.inner.settings.get();
            let home_dir = host.inner.opts.skills_home_dir.clone();
            let inventory = tokio::task::spawn_blocking(move || {
                skills.list_unified(&crate::skills::SkillListOptions {
                    disabled_global_skills: &settings.disabled_global_skills,
                    disabled_built_in_skills: &settings.disabled_built_in_skills,
                    cwd: None,
                    home_dir: home_dir.as_deref(),
                    include_built_in: false,
                })
            })
            .await
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
            Ok(CommandValue {
                global_skills: Some(inventory),
                ..Default::default()
            })
        }
        Command::GitPull {
            cwd,
            thread_id,
            cwd_only_intent,
            ..
        } => {
            if thread_id.is_none() && cwd_only_intent.is_none() {
                return Err(Refused::passing_error(command_error(
                    Reason::NotAllowed,
                    "Git writes require a thread or explicit cwd-only intent.",
                )));
            }
            let cwd_path = std::path::PathBuf::from(cwd.as_str());
            if let Err(err) = crate::forge::ws::validate_cwd_and_thread(
                host,
                cwd_path.clone(),
                thread_id.as_ref(),
            )
            .await
            {
                return Err(Refused::passing_error(err));
            }
            match host.inner.forge.git_pull(cwd_path, thread_id).await {
                Ok(result) => Ok(CommandValue {
                    git_pull: Some(result),
                    ..Default::default()
                }),
                Err(err) => Err(crate::forge::ws::map_forge_error(err.into()).into()),
            }
        }
        Command::GitCreateBranch {
            cwd,
            branch,
            start_point,
            checkout,
            thread_id,
            cwd_only_intent,
            ..
        } => {
            if thread_id.is_none() && cwd_only_intent.is_none() {
                return Err(Refused::passing_error(command_error(
                    Reason::NotAllowed,
                    "Git writes require a thread or explicit cwd-only intent.",
                )));
            }
            let cwd_path = std::path::PathBuf::from(cwd.as_str());
            if let Err(err) = crate::forge::ws::validate_cwd_and_thread(
                host,
                cwd_path.clone(),
                thread_id.as_ref(),
            )
            .await
            {
                return Err(Refused::passing_error(err));
            }
            let input = crate::forge::git_actions::CreateBranchInput {
                cwd: cwd_path.clone(),
                branch,
                start_point,
                checkout: checkout.unwrap_or(true),
            };
            let record_root = if thread_id.is_some() {
                Some(
                    host.inner
                        .forge
                        .git_worktree_root(&cwd_path)
                        .await
                        .map_err(|e| {
                            Refused::passing_error(crate::forge::ws::map_forge_error(e))
                        })?,
                )
            } else {
                None
            };
            let record_cwd =
                matching_thread_checkout(host, thread_id.as_ref(), record_root.as_deref()).await;
            let repo_lock = host
                .inner
                .forge
                .git_repository_lock(&cwd_path)
                .await
                .map_err(|e| Refused::passing_error(crate::forge::ws::map_forge_error(e)))?;
            let repo_guard = match repo_lock {
                Some(lock) => Some(lock.lock_owned().await),
                None => None,
            };
            match host
                .inner
                .forge
                .git_create_branch_guarded(input, repo_guard.as_ref())
                .await
            {
                Ok(result) => {
                    if result.checked_out {
                        record_git_branch(
                            host,
                            thread_id.as_ref(),
                            record_cwd.as_ref(),
                            &result.branch,
                        )
                        .await
                        .map_err(store_error)?;
                    }
                    Ok(CommandValue {
                        git_create_branch: Some(result),
                        ..Default::default()
                    })
                }
                Err(err) => {
                    let passing = matches!(
                        err,
                        crate::forge::host::ForgeHostError::InvalidRequest(_)
                            | crate::forge::host::ForgeHostError::Precondition(_)
                            | crate::forge::host::ForgeHostError::NotFound(_)
                            | crate::forge::host::ForgeHostError::Unavailable(_)
                            | crate::forge::host::ForgeHostError::Disabled(_)
                    );
                    let wire = crate::forge::ws::map_forge_error(err);
                    if passing {
                        Err(Refused::passing_error(wire))
                    } else {
                        Err(wire.into())
                    }
                }
            }
        }
        Command::GitPreparePullRequestThread {
            cwd,
            reference,
            mode,
            thread_id,
            ..
        } => {
            let cwd = std::path::PathBuf::from(cwd.as_str());
            crate::forge::ws::validate_cwd_and_thread(host, cwd.clone(), thread_id.as_ref())
                .await
                .map_err(Refused::from)?;
            if let Some(thread_id) = thread_id.as_ref() {
                let ws = crate::ws::remote_panel::validate_peer_thread_cwd(
                    host,
                    thread_id,
                    cwd.to_str(),
                    crate::ws::remote_panel::WorkspaceAccess::Write,
                )
                .await
                .map_err(Refused::from)?
                .ok_or_else(|| {
                    Refused::from(command_error(
                        Reason::NotAvailable,
                        "Thread has no workspace folder.",
                    ))
                })?;
                crate::ws::remote_panel::validate_peer_git_repo_boundary(&ws)
                    .await
                    .map_err(Refused::from)?;
            }
            let store = host.inner.store.clone();
            let own_thread = thread_id.clone();
            let available = Arc::new(move |target: &std::path::Path| {
                store
                    .cards()
                    .iter()
                    .filter(|card| {
                        card.archived_at.is_none() && own_thread.as_ref() != Some(&card.id)
                    })
                    .all(|card| {
                        let other = card
                            .workspace
                            .as_ref()
                            .and_then(|workspace| workspace.worktree_path.as_deref())
                            .filter(|path| !path.is_empty())
                            .unwrap_or_else(|| card.resolved_cwd());
                        if other.is_empty() {
                            return true;
                        }
                        let other = std::fs::canonicalize(other)
                            .unwrap_or_else(|_| std::path::PathBuf::from(other));
                        let target =
                            std::fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
                        !other.starts_with(&target)
                    })
            });
            match host
                .inner
                .forge
                .git_prepare_pull_request_thread(cwd, reference, mode, available)
                .await
            {
                Ok(result) => Ok(CommandValue {
                    git_prepare_pull_request_thread: Some(Box::new(result)),
                    ..Default::default()
                }),
                Err(err) => {
                    let wire = crate::forge::ws::map_forge_error(err);
                    Err(wire.into())
                }
            }
        }
        Command::GitCheckoutBranch {
            cwd,
            branch,
            thread_id,
            cwd_only_intent,
            ..
        } => {
            if thread_id.is_none() && cwd_only_intent.is_none() {
                return Err(Refused::passing_error(command_error(
                    Reason::NotAllowed,
                    "Git writes require a thread or explicit cwd-only intent.",
                )));
            }
            let cwd_path = std::path::PathBuf::from(cwd.as_str());
            if let Err(err) = crate::forge::ws::validate_cwd_and_thread(
                host,
                cwd_path.clone(),
                thread_id.as_ref(),
            )
            .await
            {
                return Err(Refused::passing_error(err));
            }
            let input = crate::forge::git_actions::CheckoutBranchInput {
                cwd: cwd_path.clone(),
                branch,
            };
            let record_root = if thread_id.is_some() {
                Some(
                    host.inner
                        .forge
                        .git_worktree_root(&cwd_path)
                        .await
                        .map_err(|e| {
                            Refused::passing_error(crate::forge::ws::map_forge_error(e))
                        })?,
                )
            } else {
                None
            };
            let record_cwd =
                matching_thread_checkout(host, thread_id.as_ref(), record_root.as_deref()).await;
            let repo_lock = host
                .inner
                .forge
                .git_repository_lock(&cwd_path)
                .await
                .map_err(|e| Refused::passing_error(crate::forge::ws::map_forge_error(e)))?;
            let repo_guard = match repo_lock {
                Some(lock) => Some(lock.lock_owned().await),
                None => None,
            };
            match host
                .inner
                .forge
                .git_checkout_branch_guarded(input, repo_guard.as_ref())
                .await
            {
                Ok(result) => {
                    record_git_branch(
                        host,
                        thread_id.as_ref(),
                        record_cwd.as_ref(),
                        &result.branch,
                    )
                    .await
                    .map_err(store_error)?;
                    Ok(CommandValue {
                        git_checkout_branch: Some(result),
                        ..Default::default()
                    })
                }
                Err(err) => {
                    let passing = matches!(
                        err,
                        crate::forge::host::ForgeHostError::InvalidRequest(_)
                            | crate::forge::host::ForgeHostError::Precondition(_)
                            | crate::forge::host::ForgeHostError::NotFound(_)
                            | crate::forge::host::ForgeHostError::Unavailable(_)
                    );
                    let wire = crate::forge::ws::map_forge_error(err);
                    if passing {
                        Err(Refused::passing_error(wire))
                    } else {
                        Err(wire.into())
                    }
                }
            }
        }
        Command::PublishRepository {
            cwd,
            provider,
            repository,
            expected_account,
            visibility,
            remote_name,
            protocol,
            thread_id,
            cwd_only_intent,
            ..
        } => {
            // Boxed: publish holds a large state across several awaits; inline it would grow every
            // command future past the debug-build stack (remote_panels overflow on 044f36fd1f).
            Box::pin(async move {
                if thread_id.is_none() && cwd_only_intent.is_none() {
                    return Err(Refused::passing_error(command_error(
                        Reason::NotAllowed,
                        "Git writes require a thread or explicit cwd-only intent.",
                    )));
                }
                let requested = std::path::PathBuf::from(cwd.as_str());
                if !requested.is_absolute() {
                    return Err(Refused::passing_error(command_error(
                        Reason::InvalidRequest,
                        "cwd must be an absolute path.",
                    )));
                }
                let cwd_path = canonical_request_folder(&requested).await?;
                if let Err(err) = crate::forge::ws::validate_cwd_and_thread(
                    host,
                    cwd_path.clone(),
                    thread_id.as_ref(),
                )
                .await
                {
                    return Err(Refused::passing_error(err));
                }
                let input = crate::forge::host::PublishRepositoryInput {
                    cwd: cwd_path,
                    provider,
                    repository,
                    expected_account,
                    visibility,
                    remote_name,
                    protocol,
                };
                match host.inner.forge.publish_repository(input).await {
                    Ok(result) => Ok(CommandValue {
                        publish_repository: Some(Box::new(result)),
                        ..Default::default()
                    }),
                    Err(err) => {
                        let passing = matches!(
                            err,
                            crate::forge::host::ForgeHostError::InvalidRequest(_)
                                | crate::forge::host::ForgeHostError::Precondition(_)
                                | crate::forge::host::ForgeHostError::Unavailable(_)
                        );
                        let wire = crate::forge::ws::map_forge_error(err);
                        if passing {
                            Err(Refused::passing_error(wire))
                        } else {
                            Err(wire.into())
                        }
                    }
                }
            })
            .await
        }
        Command::GitInit {
            cwd,
            thread_id,
            cwd_only_intent,
            ..
        } => {
            if thread_id.is_none() && cwd_only_intent.is_none() {
                return Err(Refused::passing_error(command_error(
                    Reason::NotAllowed,
                    "Git writes require a thread or explicit cwd-only intent.",
                )));
            }
            // git_init creates .git, so the folder is resolved once, that resolved folder is checked,
            // and the forge initializes it only while the path still resolves to itself (a symlink
            // swapped after the check is refused). An unresolvable folder keeps its path so the check
            // answers with its usual reason.
            if !std::path::Path::new(cwd.as_str()).is_absolute() {
                return Err(Refused::passing_error(command_error(
                    Reason::InvalidRequest,
                    "cwd must be an absolute path.",
                )));
            }
            let cwd_path = match canonical_bounded(std::path::Path::new(cwd.as_str())).await {
                Ok(path) => path,
                Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
                    return Err(Refused::passing_error(command_error(
                        Reason::WorkspaceNotResponding,
                        err.to_string(),
                    )));
                }
                Err(_) => std::path::PathBuf::from(cwd.as_str()),
            };
            if let Err(err) = crate::forge::ws::validate_cwd_and_thread(
                host,
                cwd_path.clone(),
                thread_id.as_ref(),
            )
            .await
            {
                return Err(Refused::passing_error(err));
            }
            match host.inner.forge.git_init(cwd_path).await {
                Ok(result) => Ok(CommandValue {
                    git_init: Some(result),
                    ..Default::default()
                }),
                Err(err) => {
                    let passing = matches!(
                        err,
                        crate::forge::host::ForgeHostError::InvalidRequest(_)
                            | crate::forge::host::ForgeHostError::Precondition(_)
                            | crate::forge::host::ForgeHostError::NotFound(_)
                            | crate::forge::host::ForgeHostError::Unavailable(_)
                            | crate::forge::host::ForgeHostError::Disabled(_)
                    );
                    let wire = crate::forge::ws::map_forge_error(err);
                    if passing {
                        Err(Refused::passing_error(wire))
                    } else {
                        Err(wire.into())
                    }
                }
            }
        }
        Command::GitDeleteBranch {
            cwd,
            branch,
            force,
            thread_id,
            cwd_only_intent,
            ..
        } => {
            if thread_id.is_none() && cwd_only_intent.is_none() {
                return Err(Refused::passing_error(command_error(
                    Reason::NotAllowed,
                    "Git writes require a thread or explicit cwd-only intent.",
                )));
            }
            let cwd_path = std::path::PathBuf::from(cwd.as_str());
            if let Err(err) = crate::forge::ws::validate_cwd_and_thread(
                host,
                cwd_path.clone(),
                thread_id.as_ref(),
            )
            .await
            {
                return Err(Refused::passing_error(err));
            }
            let input = crate::forge::git_actions::DeleteBranchInput {
                cwd: cwd_path,
                branch,
                force: force == Some(true),
            };
            match host.inner.forge.git_delete_branch(input).await {
                Ok(result) => Ok(CommandValue {
                    git_delete_branch: Some(result),
                    ..Default::default()
                }),
                Err(err) => {
                    let passing = matches!(
                        err,
                        crate::forge::host::ForgeHostError::InvalidRequest(_)
                            | crate::forge::host::ForgeHostError::Precondition(_)
                            | crate::forge::host::ForgeHostError::NotFound(_)
                            | crate::forge::host::ForgeHostError::Unavailable(_)
                            | crate::forge::host::ForgeHostError::Disabled(_)
                    );
                    let wire = crate::forge::ws::map_forge_error(err);
                    if passing {
                        Err(Refused::passing_error(wire))
                    } else {
                        Err(wire.into())
                    }
                }
            }
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

/// Partition 16: thread PR link / unlink / watch commands, isolated from `execute_10` for Linux
/// debug stack headroom.
async fn execute_16(host: &Host, frame: Command) -> Executed {
    match frame {
        Command::LinkThreadPullRequest {
            thread_id,
            pull_request,
            url,
            ..
        } => {
            if let Some(ref raw_url) = url
                && !goat2_contracts::valid_pr_url(raw_url, &pull_request)
            {
                return Err(Refused::passing(
                    Reason::InvalidRequest,
                    "invalid pull request url",
                ));
            }
            let Some(card) = host.inner.store.card(&thread_id) else {
                return Err(Refused::passing(Reason::ThreadNotFound, "no such thread"));
            };
            if card.archived_at.is_some() {
                return Err(Refused::passing(Reason::NotAllowed, "thread is archived"));
            }
            let Some(forge) = crate::api::WsHost::forge(host) else {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "forge is not available on this host",
                ));
            };
            let thread_cwd = Box::pin(crate::forge::ws::thread_cwd_for_card(&card))
                .await
                .map_err(Refused::passing_error)?;
            let enriched = if forge.serves_forge()
                && let Some(cwd) = thread_cwd.clone()
            {
                Box::pin(forge.pull_request_get(cwd, pull_request.clone(), false, false))
                    .await
                    .ok()
                    .map(|(summary, _)| summary)
            } else {
                None
            };
            let summary = enriched.unwrap_or_else(|| {
                let fallback_url = url
                    .filter(|u| goat2_contracts::valid_pr_url(u, &pull_request))
                    .unwrap_or_else(|| {
                        format!(
                            "https://{}/{}/pull/{}",
                            pull_request.host,
                            pull_request.repository,
                            pull_request.number.get()
                        )
                    });
                goat2_contracts::PullRequestSummary {
                    host: pull_request.host,
                    repository: pull_request.repository,
                    number: pull_request.number,
                    url: fallback_url,
                    state: goat2_contracts::PullRequestState::Open,
                    title: format!("#{}", pull_request.number.get()),
                    head_branch: String::new(),
                    base_branch: String::new(),
                    is_draft: false,
                    updated_at: None,
                    synced_at: chrono::Utc::now()
                        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    author: None,
                    additions: None,
                    deletions: None,
                    changed_files: None,
                    review_decision: None,
                    checks_state: None,
                    mergeability: None,
                    rebase_required: None,
                    labels: None,
                    viewer_review_requested: None,
                    merged_at: None,
                    closed_at: None,
                }
            });
            {
                let _watch_lock = host.inner.pr_watch_lock.lock().await;
                forge
                    .try_link_thread_pr(
                        thread_id.clone(),
                        thread_cwd.clone().unwrap_or_default(),
                        summary,
                    )
                    .map_err(crate::forge::ws::map_forge_error)?;
            }
            host.refresh_pr_card(&thread_id);
            let status = Box::pin(forge.thread_pull_request(&thread_id, thread_cwd, false))
                .await
                .map_err(crate::forge::ws::map_forge_error)?;
            Ok(CommandValue {
                thread_pull_request: Some(Box::new(status)),
                ..Default::default()
            })
        }
        Command::UnlinkThreadPullRequest {
            thread_id,
            pull_request,
            ..
        } => {
            let Some(card) = host.inner.store.card(&thread_id) else {
                return Err(Refused::passing(Reason::ThreadNotFound, "no such thread"));
            };
            if card.archived_at.is_some() {
                return Err(Refused::passing(Reason::NotAllowed, "thread is archived"));
            }
            let Some(forge) = crate::api::WsHost::forge(host) else {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "forge is not available on this host",
                ));
            };
            let thread_cwd = Box::pin(crate::forge::ws::thread_cwd_for_card(&card))
                .await
                .map_err(Refused::passing_error)?;
            // v1 Orchestrator.ts:3335-3347: atomically stop any active watch and tombstone the
            // PR link under pr_watch_lock, surfacing persistence errors fail-closed.
            Box::pin(crate::core::pr_watch::unlink_thread_pr_and_unwatch(
                host,
                &thread_id,
                &pull_request,
            ))
            .await?;
            let status = Box::pin(forge.thread_pull_request(&thread_id, thread_cwd, false))
                .await
                .map_err(crate::forge::ws::map_forge_error)?;
            Ok(CommandValue {
                thread_pull_request: Some(Box::new(status)),
                ..Default::default()
            })
        }
        Command::WatchThreadPullRequest {
            thread_id,
            pull_request,
            watching,
            url,
            ..
        } => {
            let Some(card) = host.inner.store.card(&thread_id) else {
                return Err(Refused::passing(Reason::ThreadNotFound, "no such thread"));
            };
            if card.archived_at.is_some() {
                return Err(Refused::passing(Reason::NotAllowed, "thread is archived"));
            }
            let Some(forge) = crate::api::WsHost::forge(host) else {
                return Err(Refused::passing(
                    Reason::NotAvailable,
                    "forge is not available on this host",
                ));
            };
            let thread_cwd = Box::pin(crate::forge::ws::thread_cwd_for_card(&card))
                .await
                .map_err(Refused::passing_error)?;
            if watching {
                let cwd = thread_cwd.clone().unwrap_or_default();
                Box::pin(crate::core::pr_watch::register_ui(
                    host,
                    thread_id.clone(),
                    cwd,
                    pull_request,
                    url,
                ))
                .await?;
            } else {
                Box::pin(crate::core::pr_watch::unregister_ui(
                    host,
                    &thread_id,
                    &pull_request,
                ))
                .await?;
            }
            let status = Box::pin(forge.thread_pull_request(&thread_id, thread_cwd, false))
                .await
                .map_err(crate::forge::ws::map_forge_error)?;
            Ok(CommandValue {
                thread_pull_request: Some(Box::new(status)),
                ..Default::default()
            })
        }
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

fn mcp_server_refusal(err: crate::mcp_servers::McpServerError) -> Refused {
    use crate::mcp_servers::McpServerError;
    match err {
        McpServerError::InvalidInput(msg) => command_error(Reason::InvalidRequest, msg).into(),
        McpServerError::NotFound(name) => command_error(
            Reason::McpServerNotFound,
            format!("No MCP server named '{name}'."),
        )
        .into(),
        McpServerError::Settings(msg) => command_error(Reason::NotAllowed, msg).into(),
        McpServerError::SecretStore(_) => {
            command_error(Reason::Internal, "Failed to persist MCP server secret.").into()
        }
    }
}

fn global_skill_refusal(err: crate::skills::GlobalSkillError) -> Refused {
    use crate::skills::GlobalSkillError;
    match err {
        GlobalSkillError::InvalidName
        | GlobalSkillError::InvalidPath
        | GlobalSkillError::NotADirectory => {
            command_error(Reason::InvalidRequest, err.to_string()).into()
        }
        GlobalSkillError::NotFound => command_error(Reason::SkillNotFound, err.to_string()).into(),
        GlobalSkillError::Io(e) => {
            command_error(Reason::Internal, format!("Global skills error: {e}")).into()
        }
    }
}

/// C5-15 project frames: decoded into their tool inputs and run by [crate::projects::frames]. A host
/// whose projects.json could not be opened answers `not_available` with the reason.
async fn project_frame(host: &Host, frame: &Command) -> Executed {
    use crate::projects::frames::{FrameAnswer, HostThreads, ProjectFrame};
    let projects = match &host.inner.projects {
        Ok(projects) => projects.clone(),
        Err(why) => return Err(command_error(Reason::NotAvailable, why.clone()).into()),
    };
    let decoded = match ProjectFrame::decode(&args_of(frame)) {
        Some(decoded) => decoded.map_err(|e| Refused::from(*e))?,
        None => return Err(command_error(Reason::InvalidRequest, "not a project frame").into()),
    };
    let sync_scripts = decoded.has_explicit_scripts();
    let threads = HostThreads::new(host.clone());
    let answer = tokio::task::spawn_blocking(move || {
        let (answer, replayed) = decoded.run_with_replay(&projects, &threads)?;
        // Only fresh person-authenticated WS project commands may approve/revoke setup-script
        // digests; Bot MCP callers in `core/mcp_ops.rs` call `ProjectFrame::run` directly and
        // never pass through this WS handler, and idempotent replays never re-seed/re-sync after
        // a later revocation or update.
        if !replayed {
            match &answer {
                // Explicit `scripts` on fresh person WS create/update syncs or revokes approvals.
                FrameAnswer::Created(created) if sync_scripts => {
                    projects.sync_setup_script_approval(&created.project);
                }
                FrameAnswer::Project(project) if sync_scripts => {
                    projects.sync_setup_script_approval(project);
                }
                // Fresh person WS `create_project` without explicit `scripts` seeds `goat.json`.
                FrameAnswer::Created(created) => {
                    projects.seed_setup_script_approval_if_unapproved(&created.project);
                }
                // `open_project_folder` already seeds on `created == true` inside `Projects::open_folder`.
                FrameAnswer::Opened(_) | FrameAnswer::Project(_) => {}
            }
        }
        Ok(answer)
    })
    .await
    .map_err(|e| command_error(Reason::Internal, e.to_string()))?
    .map_err(|e: Box<crate::projects::frames::Fail>| Refused::from(*e))?;
    let mut value = CommandValue::default();
    match answer {
        FrameAnswer::Created(created) => value.project_created = Some(Box::new(created)),
        FrameAnswer::Project(project) => value.project = Some(project),
        FrameAnswer::Opened(opened) => value.project_opened = Some(Box::new(opened)),
    }
    Ok(value)
}

// v1 WireProjection.ts:38-60,315-346: detail output is limited to 256 KiB.
const DETAIL_MAX: usize = 256 * 1024;
const DETAIL_MARKER: &str = "\n… output truncated for transport";

fn bound_detail(text: &mut String) {
    bound_text(text, DETAIL_MAX);
}

/// Cut text to at most \`max\` bytes, the marker included, on a character boundary (v1 truncateDetail).
fn bound_text(text: &mut String, max: usize) {
    if text.len() > max {
        let mut end = max.saturating_sub(DETAIL_MARKER.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str(DETAIL_MARKER);
    }
}

/// A JSON value within \`max\` bytes: a string is cut as text, anything larger is cut as its JSON.
/// Returns the bytes it now takes.
fn bound_value(value: &mut Value, max: usize) -> usize {
    if let Some(text) = value.as_str() {
        let mut text = text.to_owned();
        bound_text(&mut text, max);
        let len = text.len();
        *value = Value::String(text);
        return len;
    }
    let mut text = serde_json::to_string(value).unwrap_or_default();
    if text.len() > max {
        bound_text(&mut text, max);
        let len = text.len();
        *value = Value::String(text);
        return len;
    }
    text.len()
}

/// The item's latest snapshot: a live running item from the active run (live-only `ItemStarted`,
/// never logged) if one matches, else its completed line in the thread log with its body restored
/// from a blob: a tool's kept output (owner 2026-12-01) or a long text's full body. Omitted tool
/// output with no blob (lines written before tool output was kept, file patches) is re-read from
/// the engine through that line's own locator, while its session lives. Item ids can repeat across
/// runs (an ACP agent relaunched on its resumed session numbers its turns from 1 again), so with
/// `run` only that run's live or completed item matches; without it the newest match does (the
/// active run's live item first, else the newest completed line).
async fn get_turn_item(
    host: &Host,
    thread: &ThreadId,
    id: &ItemId,
    run: Option<&RunId>,
) -> CommandReply {
    let store = &host.inner.store;
    if store.last_seq(thread).is_none() {
        return Err(command_error(Reason::ThreadNotFound, "thread not found"));
    }
    // Check live running items and read `head` under `publish_order` so an item transitioning from
    // live (`ItemStarted`) to stored (`ItemCompleted`) is never missed or observed stale.
    let (running, running_other_run, head) = {
        let order = host.publish_order(thread);
        let _ordered = order.lock().expect("publish order");
        let head = store
            .last_seq(thread)
            .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
        let live_item = host
            .inner
            .live
            .lock()
            .expect("live")
            .get(thread)
            .and_then(|live| live.running_items.get(id))
            .cloned();
        match live_item {
            Some(item) if run.is_none_or(|run| item.run_id.as_ref() == Some(run)) => {
                (Some((*item).clone()), false, head)
            }
            Some(_) => (None, true, head),
            None => (None, false, head),
        }
    };
    let mut item = if let Some(item) = running {
        item
    } else {
        let store = Arc::clone(&host.inner.store);
        let thread_id = thread.clone();
        let item_id = id.clone();
        let run_id = run.cloned();
        let (mut item, engine_locator) = tokio::task::spawn_blocking(
            move || -> Result<_, Box<goat2_contracts::CommandError>> {
                let mut before = head.saturating_add(1);
                // The store seeks backwards in <= 1 MiB pages; worst case scans this thread's entire log,
                // including sealed segments, but never reads any other thread or retains the whole log.
                let completed = loop {
                    let (lines, more, first) = store
                        .read_page_cursor(&thread_id, before, 200)
                        .map_err(|e| Box::new(store_error(e)))?;
                    if let Some(item) = lines.into_iter().rev().find_map(|line| match line.event {
                        LogEvent::ItemCompleted(item)
                            if item.item.id == item_id
                                && run_id.as_ref().is_none_or(|run| item.run_id == *run) =>
                        {
                            Some(*item)
                        }
                        _ => None,
                    }) {
                        break item;
                    }
                    if !more {
                        return Err(Box::new(command_error(
                            Reason::RequestNotFound,
                            "item not found",
                        )));
                    }
                    before = first.filter(|seq| *seq < before).ok_or_else(|| {
                        Box::new(command_error(
                            Reason::Internal,
                            "thread history page did not advance",
                        ))
                    })?;
                };
                let mut item = completed.item;
                if let Some(blob) = &completed.blob {
                    let mut text = String::from_utf8(
                        store
                            .read_blob(&thread_id, blob)
                            .map_err(|e| Box::new(store_error(e)))?,
                    )
                    .map_err(|_| {
                        Box::new(command_error(Reason::Internal, "item blob is not UTF-8"))
                    })?;
                    // Restored text obeys the same detail limit as output (lane E review P2). A dynamic
                    // tool's blob is JSON: it is read whole and bounded as a value below.
                    if !matches!(item.body, TurnItemBody::DynamicTool { .. }) {
                        bound_detail(&mut text);
                    }
                    match &mut item.body {
                        // The tool's kept output: the engine is not asked (ItemCompleted.blob).
                        TurnItemBody::CommandExecution {
                            output,
                            output_omitted,
                            ..
                        } => {
                            *output = Some(text);
                            *output_omitted = None;
                        }
                        TurnItemBody::DynamicTool {
                            output,
                            output_omitted,
                            ..
                        } => {
                            let value = serde_json::from_str(&text).map_err(|_| {
                                Box::new(command_error(
                                    Reason::Internal,
                                    "the kept tool output is not JSON",
                                ))
                            })?;
                            *output = Some(value);
                            *output_omitted = None;
                        }
                        TurnItemBody::UserMessage { text: field, .. }
                        | TurnItemBody::AssistantMessage { text: field, .. }
                        | TurnItemBody::Reasoning { text: field, .. } => *field = text,
                        TurnItemBody::ProposedPlan { markdown, .. } => *markdown = text,
                        TurnItemBody::FileChange {
                            diff_str,
                            patch,
                            patch_omitted,
                            ..
                        } => {
                            if *patch_omitted == Some(true) {
                                *patch = Some(text);
                                *patch_omitted = None;
                            } else {
                                *diff_str = Some(text);
                            }
                        }
                        TurnItemBody::Subagent { result, .. } => *result = Some(text),
                        TurnItemBody::SystemNotice { message, .. } => *message = text,
                        TurnItemBody::Compaction { summary, .. } => *summary = Some(text),
                        _ => {
                            return Err(Box::new(command_error(
                                Reason::Internal,
                                "item has an unexpected blob",
                            )));
                        }
                    }
                }
                Ok((item, completed.engine_locator))
            },
        )
        .await
        .map_err(|e| command_error(Reason::Internal, format!("item lookup failed: {e}")))?
        .map_err(|e| *e)?;
        let omitted = match &item.body {
            TurnItemBody::CommandExecution { output_omitted, .. }
            | TurnItemBody::DynamicTool { output_omitted, .. } => *output_omitted == Some(true),
            TurnItemBody::FileChange { patch_omitted, .. } => *patch_omitted == Some(true),
            _ => false,
        };
        if omitted {
            let session = host
                .inner
                .sessions
                .lock()
                .expect("sessions")
                .get(thread)
                .map(|(_, session)| Arc::clone(session))
                .ok_or_else(|| command_error(Reason::NotAvailable, "no session is running"))?;
            let locator = engine_locator.as_ref().ok_or_else(|| {
                command_error(Reason::NotAvailable, "this item has no engine locator")
            })?;
            let read = session
                .read_item(locator)
                .await
                .map_err(|error| match error {
                    goat2_engine_api::EngineError::Unsupported(_) => command_error(
                        Reason::NotAvailable,
                        "this engine cannot re-read tool output",
                    ),
                    // The engine no longer has that turn or item (another engine thread, a reset).
                    goat2_engine_api::EngineError::Unavailable(_) => {
                        command_error(Reason::NotAvailable, "the engine no longer has this item")
                    }
                    _ => command_error(Reason::Internal, "the engine could not read this item"),
                })?;
            // Retain all identity, status and summary fields from the log, trusting only the body
            // field requested from the engine's locator.
            match (&mut item.body, read.body) {
                (
                    TurnItemBody::CommandExecution {
                        output,
                        output_omitted,
                        ..
                    },
                    TurnItemBody::CommandExecution { output: full, .. },
                ) => {
                    *output = full;
                    *output_omitted = None;
                    // Read back from the engine: the same ruleset as every stored command item.
                    if let Some(output) = output {
                        crate::secrets::redact_in_place(output);
                    }
                }
                (
                    TurnItemBody::DynamicTool {
                        input,
                        output,
                        output_omitted,
                        ..
                    },
                    TurnItemBody::DynamicTool {
                        input: full_input,
                        output: full,
                        ..
                    },
                ) => {
                    // The log keeps at most a call's target (lane B: a goat_call is logged as {path});
                    // the engine's full arguments win whenever it returns them (v1's detail view returned
                    // them; bounded below).
                    if !full_input.is_null() {
                        *input = full_input;
                    }
                    *output = full;
                    *output_omitted = None;
                }
                (
                    TurnItemBody::FileChange {
                        patch,
                        patch_omitted,
                        ..
                    },
                    TurnItemBody::FileChange { patch: full, .. },
                ) => {
                    *patch = full.map(|raw| {
                        let scrubbed = if host.inner.approval_values.is_empty() {
                            raw
                        } else {
                            goat2_thread_store::scrub_unified_patch_with(&raw, |text| {
                                host.inner.approval_values.redact(text)
                            })
                        };
                        goat2_thread_store::scrub_unified_patch_with(
                            &scrubbed,
                            crate::secrets::redact::redact_text,
                        )
                    });
                    *patch_omitted = None;
                }
                _ => {
                    return Err(command_error(
                        Reason::Internal,
                        "the engine returned a different item type",
                    ));
                }
            }
            let missing = match &item.body {
                TurnItemBody::CommandExecution { output, .. } => output.is_none(),
                TurnItemBody::DynamicTool { output, .. } => output.is_none(),
                TurnItemBody::FileChange { patch, .. } => patch.is_none(),
                _ => false,
            };
            if missing {
                return Err(command_error(
                    Reason::NotAvailable,
                    "the engine did not return the omitted tool output",
                ));
            }
        }
        item
    };
    match &mut item.body {
        TurnItemBody::CommandExecution {
            output: Some(output),
            ..
        } => bound_detail(output),
        // One 256 KiB budget for a tool's output and its arguments together (lane E): the output
        // first, the arguments get what is left (at least the marker's room).
        TurnItemBody::DynamicTool { input, output, .. } => {
            let used = output
                .as_mut()
                .map_or(0, |output| bound_value(output, DETAIL_MAX));
            if !input.is_null() {
                bound_value(
                    input,
                    DETAIL_MAX
                        .saturating_sub(used)
                        .max(DETAIL_MARKER.len() + 64),
                );
            }
        }
        TurnItemBody::FileChange { patch, .. }
            if patch.as_ref().is_some_and(|p| p.len() > DETAIL_MAX) =>
        {
            *patch = None
        }
        TurnItemBody::Subagent {
            result: Some(result),
            ..
        } => bound_detail(result),
        _ => {}
    }
    // G25 2C (C5-40): a native subagent's run as its running session can read it (the child's
    // transcript). Reply-only: never appended, never sent live. Read outside every host lock and
    // bounded in time; anything that fails leaves the reply as the log has it.
    let mut subagent_activity = None;
    if matches!(item.body, TurnItemBody::Subagent { .. }) && !running_other_run {
        let session = host
            .inner
            .sessions
            .lock()
            .expect("sessions")
            .get(thread)
            .map(|(_, session)| Arc::clone(session));
        if let Some(session) = session
            && let Ok(Ok(Some(detail))) = tokio::time::timeout(
                SUBAGENT_DETAIL_TIMEOUT,
                session.read_subagent_detail(item.id.as_str()),
            )
            .await
            && let TurnItemBody::Subagent {
                result,
                model,
                duration_ms,
                ..
            } = &mut item.body
        {
            if result.is_none() {
                *result = detail.result.map(|mut text| {
                    bound_detail(&mut text);
                    text
                });
            }
            if model.is_none() {
                // The contract's one-line name rule, so a bad driver value cannot fail the reply.
                *model = detail.model.filter(|m| {
                    !m.trim().is_empty()
                        && m.encode_utf16().count() <= 200
                        && !m
                            .chars()
                            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
                });
            }
            if duration_ms.is_none() {
                *duration_ms = detail.duration_ms;
            }
            subagent_activity = Some(detail.activity);
        }
    }
    Ok(CommandValue {
        turn_item: Some(item),
        subagent_activity,
        ..Default::default()
    })
}

/// How long get_turn_item waits for a subagent transcript read.
const SUBAGENT_DETAIL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
enum PatchProviderReceipt {
    Ok {
        enabled: bool,
        code_mode: goat2_contracts::ProviderCodeMode,
    },
    Err {
        error: CommandError,
    },
}

/// Atomically patches `enabled` and/or `code_mode` on an existing provider instance with
/// `command_lock` serialization, durable pending-first `command_receipts` reservation and
/// finalization (surviving target host restart, LRU eviction, and mid-mutation crashes), and
/// writer-locked read-modify-write so concurrent person renames, enables, or deletes are never
/// clobbered or undone.
pub(crate) async fn patch_existing_provider_instance_idempotent(
    host: &Host,
    client_request_id: String,
    instance_id: String,
    enabled: Option<bool>,
    code_mode: Option<goat2_contracts::ProviderCodeMode>,
) -> Result<(bool, goat2_contracts::ProviderCodeMode), CommandError> {
    if enabled.is_none() && code_mode.is_none() {
        return Err(command_error(
            Reason::InvalidRequest,
            "at least one of enabled or codeMode must be provided",
        ));
    }
    if host.inner.providers.instance(&instance_id).is_none() {
        let _ = host
            .providers_ready(crate::providers::FIRST_LIST_WAIT)
            .await;
    }
    let _guard = host
        .inner
        .command_lock
        .lock("patch_provider_instance")
        .await;
    let args = serde_json::json!({
        "type": "patch_provider_instance",
        "instanceId": instance_id,
        "enabled": enabled,
        "codeMode": code_mode,
    });
    let cached = {
        let mut dedupe = host.inner.dedupe.lock().expect("dedupe");
        dedupe.get(&client_request_id).map(|entry| {
            let outcome = dedupe.patch_provider_outcome(&client_request_id);
            (entry, outcome)
        })
    };
    if let Some((entry, outcome)) = cached {
        if entry.args.as_ref() != Some(&args) {
            return Err(command_error(
                Reason::IdempotencyConflict,
                "clientRequestId was already used with different arguments",
            ));
        }
        if !entry.rerun {
            return match entry.reply {
                Ok(_) => {
                    if let Some(saved) = outcome {
                        Ok(saved)
                    } else {
                        Err(command_error(
                            Reason::UnknownOutcome,
                            "the previous provider patch outcome could not be recovered",
                        ))
                    }
                }
                Err(err) => Err(err),
            };
        }
    }
    // Check and durably reserve the receipt BEFORE mutating provider state. Fails closed when the
    // receipt store is unavailable, on argument conflict, or if an earlier attempt crashed after
    // reservation without finalizing its receipt.
    let key_host = host.clone();
    let keys = tokio::task::spawn_blocking(move || key_host.keys())
        .await
        .map_err(|_| command_error(Reason::NotAvailable, "command receipt store unavailable"))?;
    let pending_marker = serde_json::json!({ "pending": true });
    let reserved = crate::core::command_receipts::reserve_raw(
        &keys,
        &client_request_id,
        &args,
        &pending_marker,
    )
    .await
    .map_err(|()| command_error(Reason::NotAvailable, "command receipt store unavailable"))?;
    if let Some(found) = reserved {
        return match found {
            crate::core::command_receipts::RawFound::Conflict => Err(command_error(
                Reason::IdempotencyConflict,
                "clientRequestId was already used with different arguments",
            )),
            crate::core::command_receipts::RawFound::Replay(raw) => {
                if raw.get("pending") == Some(&serde_json::Value::Bool(true)) {
                    return Err(command_error(
                        Reason::UnknownOutcome,
                        "a previous attempt with this clientRequestId did not finish recording its receipt",
                    ));
                }
                let parsed: PatchProviderReceipt = serde_json::from_value(raw).map_err(|_| {
                    command_error(
                        Reason::UnknownOutcome,
                        "the saved provider patch receipt could not be decoded",
                    )
                })?;
                let (reply, outcome) = match parsed {
                    PatchProviderReceipt::Ok { enabled, code_mode } => {
                        (Ok(CommandValue::default()), Ok((enabled, code_mode)))
                    }
                    PatchProviderReceipt::Err { error } => (Err(error.clone()), Err(error)),
                };
                {
                    let mut dedupe = host.inner.dedupe.lock().expect("dedupe");
                    dedupe.insert(
                        client_request_id.clone(),
                        DedupeEntry {
                            args: Some(args),
                            rebuilt: None,
                            reply,
                            rerun: false,
                        },
                    );
                    if let Ok(val) = outcome {
                        dedupe.insert_patch_provider_outcome(client_request_id, val);
                    }
                }
                outcome
            }
        };
    }

    let patch_res = host
        .inner
        .providers
        .patch_existing_instance(host, &instance_id, enabled, code_mode)
        .map_err(provider_refusal);
    let receipt_payload = match &patch_res {
        Ok((next_enabled, effective_code_mode)) => PatchProviderReceipt::Ok {
            enabled: *next_enabled,
            code_mode: *effective_code_mode,
        },
        Err(error) => PatchProviderReceipt::Err {
            error: error.clone(),
        },
    };
    let receipt_json = serde_json::to_value(&receipt_payload).map_err(|_| {
        command_error(
            Reason::UnknownOutcome,
            "command completed but its receipt could not be encoded",
        )
    })?;
    let finalized = crate::core::command_receipts::finalize_raw(
        &keys,
        &client_request_id,
        &args,
        &receipt_json,
    )
    .await
    .is_ok();
    let reply: CommandReply = if finalized {
        patch_res
            .as_ref()
            .map(|_| CommandValue::default())
            .map_err(Clone::clone)
    } else {
        Err(command_error(
            Reason::UnknownOutcome,
            "command completed but its receipt could not be stored",
        ))
    };
    {
        let mut dedupe = host.inner.dedupe.lock().expect("dedupe");
        dedupe.insert(
            client_request_id.clone(),
            DedupeEntry {
                args: Some(args),
                rebuilt: None,
                reply: reply.clone(),
                rerun: false,
            },
        );
        if finalized && let Ok(outcome) = patch_res {
            dedupe.insert_patch_provider_outcome(client_request_id, outcome);
        }
    }
    reply?;
    let (next_enabled, effective_code_mode) = patch_res?;
    if next_enabled && enabled == Some(true) {
        let probing = host.clone();
        let id = instance_id;
        let task = tokio::spawn(async move {
            let _ = probing.inner.providers.refresh(&probing, Some(&id)).await;
        });
        host.track(&task);
    }
    Ok((next_enabled, effective_code_mode))
}

fn provider_refusal(refusal: crate::providers::ProviderRefusal) -> crate::api::CommandError {
    use crate::providers::ProviderRefusal as R;
    match refusal {
        R::NotFound(m) => command_error(Reason::ProviderNotFound, m),
        R::DriverUnavailable(m) => command_error(Reason::DriverUnavailable, m),
        R::NotAvailable(m) => command_error(Reason::NotAvailable, m),
        R::Invalid(m) => command_error(Reason::InvalidRequest, m),
        R::Internal(m) => command_error(Reason::Internal, m),
    }
}

/// [provider_refusal] for refresh_providers and the sign-in commands, whose `not_available` is
/// given before they did anything (provider settings being saved, a sign-in the driver does not
/// support; auth_logout's re-probe started before it is harmless to repeat): it is passing.
fn provider_refusal_passing(refusal: crate::providers::ProviderRefusal) -> Refused {
    match refusal {
        crate::providers::ProviderRefusal::NotAvailable(m) => {
            Refused::passing(Reason::NotAvailable, m)
        }
        other => provider_refusal(other).into(),
    }
}

// ---------------------------------------------------------------- ACP registry

/// The host's ACP registry; a host without one refuses as a module that has not landed (passing).
#[allow(clippy::result_large_err)]
fn acp_registry(host: &Host) -> Result<&crate::engine::acp::RegistrySource, Refused> {
    host.inner.acp_registry.get().ok_or_else(|| {
        Refused::passing(
            Reason::NotAvailable,
            "this command is not available in this host build yet",
        )
    })
}

/// v1 `AcpRegistryOperationError` (its message is the catalog's detail) as a command refusal.
/// The catalog's `registry_unavailable` (its index refresh, before any install) is passing; the
/// wire shape mismatch, which can follow an install, is replayed.
fn registry_refusal(refusal: crate::engine::acp::RegistryRefusal) -> Refused {
    use crate::engine::acp::RegistryRefusal as R;
    use goat2_engine_acp::registry::contracts::AcpRegistryOperationErrorReason as Why;
    match refusal {
        R::Invalid(m) => command_error(Reason::InvalidRequest, m).into(),
        R::Failed(e) => match e.reason {
            Why::RegistryUnavailable => Refused::passing(Reason::NotAvailable, e.detail),
            Why::AgentNotFound => command_error(Reason::ProviderNotFound, e.detail).into(),
            _ => command_error(Reason::DriverUnavailable, e.detail).into(),
        },
        R::ShapeMismatch => command_error(
            Reason::NotAvailable,
            crate::engine::acp::REGISTRY_SHAPE_MISMATCH,
        )
        .into(),
    }
}

/// v1 `server.acceptAcpRegistryUrlAuth`: true when the person's consent reached the agent. A
/// registry probe's sign-in waits in the coordinator (v1 `acceptUrlAuthentication`); a session's
/// is the thread's open `signin` request, whose id the provider row shows as its elicitation id,
/// and is accepted as that request. Anything else (answered, expired, another instance) is false.
async fn accept_url_auth(
    host: &Host,
    instance_id: &ProviderInstanceId,
    elicitation_id: &str,
) -> bool {
    if host
        .inner
        .acp_registry
        .get()
        .is_some_and(|r| r.accept_url_auth(instance_id.as_str(), elicitation_id))
    {
        return true;
    }
    let link = host.signin_links().into_iter().find(|link| {
        link.request_id.as_str() == elicitation_id
            && host
                .inner
                .store
                .card(&link.thread_id)
                .is_some_and(|c| &c.engine.provider_instance_id == instance_id)
    });
    let Some(link) = link else {
        return false;
    };
    let resolution = Resolution {
        request_id: link.request_id,
        outcome: goat2_contracts::RequestOutcome::Accept,
        option_id: None,
        text: None,
        answers: None,
        answered_by: None,
    };
    ask(host, &link.thread_id, |tx| Msg::Resolve(resolution, tx))
        .await
        .is_ok()
}

/// A thread action through the thread's actor; the reply names the thread.
// CommandError passes clippy's 128-byte limit once serde_json/preserve_order is unified (see
// [change]).
#[allow(clippy::result_large_err)]
async fn organize(host: &Host, thread_id: &ThreadId, op: OrganizeOp) -> Executed {
    host.organize(thread_id, op).await?;
    Ok(thread_value(thread_id))
}

/// A `thread.changed` decided on the thread's current card and committed only on that card;
/// decided again on a newer one. `Ok(None)` from `decide` = nothing to write; `Err(message)` refuses
/// (`not_allowed`).
// CommandError passes clippy's 128-byte limit once serde_json/preserve_order is unified (see
// [change]).
#[allow(clippy::result_large_err)]
fn change_on_card(
    host: &Host,
    thread_id: &ThreadId,
    decide: impl Fn(&ThreadCard) -> Result<Option<ThreadChanged>, String>,
) -> CommandReply {
    if host.inner.store.card(thread_id).is_none() {
        return Err(command_error(Reason::ThreadNotFound, "thread not found"));
    }
    // Decided and appended as one step with the card read (no other write lands between).
    let mut refused = None;
    host.append_decided(thread_id, |card| match decide(card) {
        Ok(Some(changed)) => vec![LogEvent::ThreadChanged(Box::new(changed))],
        Ok(None) => Vec::new(),
        Err(refusal) => {
            refused = Some(refusal);
            Vec::new()
        }
    })
    .map_err(store_error)?;
    match refused {
        Some(refusal) => Err(command_error(Reason::NotAllowed, refusal)),
        None => Ok(thread_value(thread_id)),
    }
}

// CommandError passes clippy's 128-byte limit once serde_json/preserve_order is unified into the
// workspace (agent-client-protocol enables it); the reply type is the contract's, kept as is.
#[allow(clippy::result_large_err)]
fn change(host: &Host, thread_id: &ThreadId, changed: ThreadChanged) -> CommandReply {
    if host.inner.store.card(thread_id).is_none() {
        return Err(command_error(Reason::ThreadNotFound, "thread not found"));
    }
    host.append(thread_id, vec![LogEvent::ThreadChanged(Box::new(changed))])
        .map_err(store_error)?;
    Ok(thread_value(thread_id))
}

/// Applies a `ThreadChanged` update; when `runtime_mode` is being changed, routes the append
/// through the target thread actor (`Msg::ChangeThread`) so it serializes against any concurrent
/// `InterruptWithCeiling` / `InputWithCeiling` / `OrganizeWithCeiling`.
async fn change_maybe_serialized(
    host: &Host,
    thread_id: &ThreadId,
    changed: ThreadChanged,
) -> CommandReply {
    if changed.runtime_mode.is_none() {
        return change(host, thread_id, changed);
    }
    if host.inner.store.card(thread_id).is_none() {
        return Err(command_error(Reason::ThreadNotFound, "thread not found"));
    }
    ask(host, thread_id, |reply| {
        Msg::ChangeThread(Box::new(changed), reply)
    })
    .await
    .map_err(|r| command_error(r.code, r.message))?;
    Ok(thread_value(thread_id))
}

/// G16 (v1 ChatView.logic.ts:959, ProviderSessionTransitionPolicy.ts @ 916b5ccc1b2): true when
/// `selection` moves this started thread to another provider instance through a context handoff,
/// allowed when this host delivers handoffs ([super::HostOptions::provider_handoff]) and both
/// drivers report `supportsProviderSwitchingViaHandoff`. False otherwise, and [provider_change]
/// answers (G9's refusal for a started thread).
///
/// Gap against v1, recorded in PROVENANCE: v1's continuation key is per shared home
/// (CodexHomeLayout.ts:61/70 `codex:home:<path>`, Claude likewise), so two instances sharing a
/// home get `restart_and_resume` and keep the native session. Here every cross-instance move is
/// a summary handoff.
///
/// "Started" is the store's rule for both `thread.changed` and `provider.switched` (lane A,
/// 0c0e297e55a): an input, a run or an engine ref, so a native fork moves before its first input.
#[allow(clippy::result_large_err)]
pub(crate) fn provider_switch(
    host: &Host,
    thread_id: &ThreadId,
    selection: &goat2_contracts::ModelSelection,
) -> Result<bool, goat2_contracts::CommandError> {
    if !host.inner.opts.provider_handoff {
        return Ok(false);
    }
    let Some(card) = host.inner.store.card(thread_id) else {
        return Err(command_error(Reason::ThreadNotFound, "thread not found"));
    };
    let current = card.engine.provider_instance_id.to_string();
    let wanted = selection.instance_id.to_string();
    if wanted == current || !thread_started(host, &card) {
        return Ok(false);
    }
    let providers = &host.inner.providers;
    let Some(target) = providers.instance(&wanted) else {
        return Ok(false);
    };
    let handoff = |id: &str| {
        providers
            .capabilities_of(id)
            .is_some_and(|c| c.sessions.supports_provider_switching_via_handoff)
    };
    if !handoff(&current) || !handoff(&wanted) {
        return Ok(false);
    }
    if !target.enabled {
        return Err(command_error(
            Reason::InvalidRequest,
            format!("provider {wanted} is turned off in settings"),
        ));
    }
    // The move takes the model with it: one only another driver lists would run under the
    // wrong driver there (as for a move before the first input).
    if let Some(other) = providers.model_elsewhere(&wanted, &selection.model) {
        let (to, theirs) = provider_names(host, &wanted, &other);
        return Err(command_error(
            Reason::InvalidRequest,
            format!(
                "{} is a {theirs} model; pick a {to} model.",
                selection.model
            ),
        ));
    }
    Ok(true)
}

/// The store's condition for a started thread (lane C, goat2_contracts_g9): an engine session
/// recorded, or an input or a run.
pub(crate) fn thread_started(host: &Host, card: &goat2_contracts::ThreadCard) -> bool {
    card.engine_ref.is_some()
        || host
            .inner
            .store
            .fold(&card.id)
            .as_ref()
            .is_none_or(|f| f.counters.inputs > 0 || f.counters.runs > 0)
}

/// Gap G9 (owner decision following v1 deriveLockedProvider, ChatView.logic.ts:910
/// @916b5ccc1b2): a model on another provider instance moves the thread to that instance only
/// before the thread's first input (the store refuses it later too); a started thread keeps its
/// provider and the change is refused, since its engine starts through
/// card.engine.providerInstanceId and would run the new model's name on the old driver.
/// Same-instance model and effort changes stay allowed. Ok(Some(instance)) = write the move.
#[allow(clippy::result_large_err)]
pub(crate) fn provider_change(
    host: &Host,
    thread_id: &ThreadId,
    selection: &goat2_contracts::ModelSelection,
) -> Result<Option<goat2_contracts::ProviderInstanceId>, goat2_contracts::CommandError> {
    let Some(card) = host.inner.store.card(thread_id) else {
        return Err(command_error(Reason::ThreadNotFound, "thread not found"));
    };
    let current = card.engine.provider_instance_id.to_string();
    let wanted = selection.instance_id.to_string();
    if wanted == current {
        // G9c: a model another provider lists and this instance does not would run under the
        // wrong driver too; ids nobody lists (custom models) stay allowed.
        if let Some(other) = host
            .inner
            .providers
            .model_elsewhere(&current, &selection.model)
        {
            let (thing, replacement) = if card.kind == goat2_contracts::ThreadKind::Bot {
                ("bot", "Create a new bot")
            } else {
                ("thread", "Start a new thread")
            };
            let (own, theirs) = provider_names(host, &current, &other);
            return Err(command_error(
                Reason::InvalidRequest,
                format!("This {thing} runs on {own}. {replacement} to use {theirs}."),
            ));
        }
        return Ok(None);
    }
    let to_instance = host.inner.providers.instance(&wanted);
    if !thread_started(host, &card) {
        return match &to_instance {
            None => Err(command_error(
                Reason::InvalidRequest,
                format!("No provider instance {wanted}."),
            )),
            // The same refusal its first start would give (Providers::start_target).
            Some(instance) if !instance.enabled => Err(command_error(
                Reason::InvalidRequest,
                format!("provider {wanted} is turned off in settings"),
            )),
            Some(_) => {
                // A move takes the model with it: one only another driver lists would run under
                // the wrong driver there too (custom ids stay allowed, as for same-instance
                // changes above).
                if let Some(other) = host
                    .inner
                    .providers
                    .model_elsewhere(&wanted, &selection.model)
                {
                    let (to, theirs) = provider_names(host, &wanted, &other);
                    return Err(command_error(
                        Reason::InvalidRequest,
                        format!(
                            "{} is a {theirs} model; pick a {to} model.",
                            selection.model
                        ),
                    ));
                }
                Ok(Some(selection.instance_id.clone()))
            }
        };
    }
    let (thing, replacement) = if card.kind == goat2_contracts::ThreadKind::Bot {
        ("bot", "Create a new bot")
    } else {
        ("thread", "Start a new thread")
    };
    let (own, theirs) = provider_names(host, &current, &wanted);
    let message = format!("This {thing} runs on {own}. {replacement} to use {theirs}.");
    Err(command_error(Reason::InvalidRequest, message))
}

/// How the provider lock names two instances: by driver ("Codex", "Claude") when the drivers
/// differ; two instances of one driver by the name given in Settings > Providers ("Codex
/// (Account 2)"), else by id, the driver's default instance (id = driver) as just "Codex".
pub(crate) fn provider_names(host: &Host, own: &str, other: &str) -> (String, String) {
    let instance = |id: &str| host.inner.providers.instance(id);
    let (own_i, other_i) = (instance(own), instance(other));
    let driver = |i: &Option<ProviderInstance>, id: &str| {
        i.as_ref()
            .map_or_else(|| id.to_owned(), |i| i.driver.clone())
    };
    let (own_d, other_d) = (driver(&own_i, own), driver(&other_i, other));
    if own_d != other_d {
        return (
            driver_display_name(&own_d).to_owned(),
            driver_display_name(&other_d).to_owned(),
        );
    }
    let label = |i: &Option<ProviderInstance>, id: &str, d: &str| {
        let shown = driver_display_name(d);
        match i.as_ref().and_then(|i| i.display_name.as_deref()) {
            Some(name) => format!("{shown} ({name})"),
            None if id == d => shown.to_owned(),
            None => format!("{shown} ({id})"),
        }
    };
    (label(&own_i, own, &own_d), label(&other_i, other, &other_d))
}

/// v1 PROVIDER_DISPLAY_NAMES (packages/contracts/src/model.ts:196 @916b5ccc1b2); other kinds
/// show as their slug.
pub(crate) fn driver_display_name(driver: &str) -> &str {
    match driver {
        "antigravity" => "Antigravity",
        "codex" => "Codex",
        "claudeAgent" => "Claude",
        "cursor" => "Cursor",
        "grok" => "Grok",
        "fx" => "fx",
        "muse" => "Muse Code",
        "acpRegistry" => "ACP Registry",
        "pi" => "Pi",
        "opencode" => "OpenCode",
        other => other,
    }
}

pub(crate) fn spawn_close_thread_terminals(host: &Host, thread_ids: Vec<ThreadId>) {
    if thread_ids.is_empty() {
        return;
    }
    let terminals = host.inner.terminals.clone();
    let cleanup = tokio::spawn(async move {
        for tid in thread_ids {
            if let Err(err) = terminals.close_thread(tid.as_str()).await {
                tracing::warn!(
                    thread_id = %tid,
                    error = %err,
                    "failed to close thread terminals after archive"
                );
            }
        }
    });
    host.track(&cleanup);
}

pub(crate) fn spawn_release_thread_devices(host: &Host, thread_ids: Vec<ThreadId>) {
    if thread_ids.is_empty() {
        return;
    }
    let devices = host.inner.devices.clone();
    let cleanup = tokio::spawn(async move {
        for tid in thread_ids {
            devices.release_thread(tid.as_str()).await;
        }
    });
    host.track(&cleanup);
}

#[allow(clippy::result_large_err)]
pub(crate) fn archive_thread(host: &Host, thread_id: &ThreadId, archived: bool) -> CommandReply {
    if !archived
        && crate::bot::registry::bot_of_thread(host, thread_id)
            .is_some_and(|b| b.archived_at.is_some())
    {
        return Err(command_error(
            Reason::NotAllowed,
            "restore the bot before unarchiving its session thread",
        ));
    }
    let store = &host.inner.store;
    let card = store
        .card(thread_id)
        .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
    let set_archived = |id: &ThreadId, at: Option<String>| {
        change(
            host,
            id,
            ThreadChanged {
                archived_at: Some(at),
                ..Default::default()
            },
        )
    };
    if card.side_chat_of.is_some() {
        let reply = set_archived(thread_id, archived.then(crate::util::now_rfc3339))?;
        if archived {
            spawn_close_thread_terminals(host, vec![thread_id.clone()]);
            spawn_release_thread_devices(host, vec![thread_id.clone()]);
        }
        return Ok(reply);
    }
    if card.archived_at.is_some() == archived {
        return Ok(thread_value(thread_id));
    }
    let sides = store
        .cards()
        .into_iter()
        .filter(|side| side.side_chat_of.as_ref() == Some(thread_id));
    if archived {
        // A direct side-chat archive uses milliseconds, so it cannot share this stamp.
        // Side chats go first: if a write fails, the parent stays open and a retry runs the whole
        // cascade again, restamping side chats an earlier failed attempt already archived.
        let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
        let mut to_close = Vec::new();
        for side in sides.filter(|side| side.archived_at.as_deref().is_none_or(cascade_stamp)) {
            set_archived(&side.id, Some(at.clone()))?;
            to_close.push(side.id);
        }
        let reply = set_archived(thread_id, Some(at))?;
        to_close.push(thread_id.clone());
        spawn_release_thread_devices(host, to_close.clone());
        spawn_close_thread_terminals(host, to_close);
        Ok(reply)
    } else {
        // Release the cascade's side chats before clearing the timestamp needed to retry it.
        if let Some(at) = card.archived_at {
            for side in sides.filter(|side| side.archived_at.as_ref() == Some(&at)) {
                set_archived(&side.id, None)?;
            }
        }
        set_archived(thread_id, None)
    }
}

/// A parent cascade stamps nanoseconds; a direct archive (`now_rfc3339`) stamps milliseconds.
fn cascade_stamp(at: &str) -> bool {
    at.split_once('.')
        .is_some_and(|(_, fraction)| fraction.bytes().take_while(u8::is_ascii_digit).count() == 9)
}

async fn queue(host: &Host, thread_id: &ThreadId, edit: QueueEdit) -> Executed {
    ask(host, thread_id, |tx| Msg::Queue(edit, tx)).await?;
    Ok(CommandValue {
        thread_id: Some(thread_id.clone()),
        ..Default::default()
    })
}

/// Rebuild the recent-id table from `input.accepted.clientRequestId` of active and recent
/// threads, so a UI resend after a lost reply is answered from the log.
pub(crate) async fn rebuild_dedupe(host: &Host) {
    let store = host.inner.store.clone();
    let mut cards = store.cards();
    cards.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    let ids: Vec<ThreadId> = cards
        .iter()
        .enumerate()
        .filter(|(i, c)| *i < 50 || c.status != ThreadStatus::Idle)
        // Sequence one is thread.created. It holds no input.accepted to restore.
        .filter(|(_, c)| c.applied_seq > 1)
        .map(|(_, c)| c.id.clone())
        .collect();
    let found = tokio::task::spawn_blocking(move || {
        let mut found = Vec::new();
        for id in ids {
            let Ok(lines) = store.read_after(&id, 0) else {
                continue;
            };
            let mut seen_input = false;
            let mut project_id = None;
            for line in lines {
                if let LogEvent::ThreadCreated(created) = &line.event {
                    project_id = created.project_id.clone();
                }
                if let LogEvent::InputAccepted(input) = line.event {
                    let first_input = !seen_input;
                    seen_input = true;
                    if input.from.is_human() {
                        let rebuilt = RebuiltInput {
                            thread_id: id.clone(),
                            text: input.text,
                            attachments: input.attachments,
                            context_records: input.context_records,
                            first_input,
                            project_id: project_id.clone(),
                            model_override: input.model_override,
                        };
                        found.push((
                            line.at,
                            input.client_request_id,
                            id.clone(),
                            input.input_id,
                            rebuilt,
                        ));
                    }
                }
            }
        }
        // Oldest first so the newest DEDUPE_KEEP entries remain in the bounded cache.
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    })
    .await
    .unwrap_or_default();
    let mut dedupe = host.inner.dedupe.lock().expect("dedupe");
    for (_, key, thread_id, input_id, rebuilt) in found {
        dedupe.insert_if_absent(
            key,
            DedupeEntry {
                args: None,
                rebuilt: Some(rebuilt),
                rerun: false,
                reply: Ok(CommandValue {
                    thread_id: Some(thread_id),
                    input_id: Some(input_id),
                    ..Default::default()
                }),
            },
        );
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
    fn storage_measure_dir(&self) -> Option<std::path::PathBuf> {
        Some(self.inner.opts.data_dir.clone())
    }
    fn auto_update_state(&self) -> Option<goat2_contracts::FleetAutoUpdateState> {
        self.inner
            .auto_update
            .get()
            .and_then(|runner| runner.state())
    }
    fn reconcile_remote_card_holds(&self, links: &Arc<crate::pen_links::PenLinks>) {
        self.inner.remote_dispatch.reconcile_card_holds(links);
    }
    async fn remote_list_refs(
        &self,
        machine: &goat2_contracts::MachineRef,
        request: crate::vcs_refs::ListRefsRequest,
    ) -> Result<goat2_contracts::VcsListRefsResult, CommandError> {
        crate::mcp::remote_dispatch::ui_list_refs(self, machine, request).await
    }
    async fn remote_mcp_status(&self) -> Result<Value, crate::api::RemoteMcpHttpError> {
        self.inner.remote_mcp.status().await
    }
    async fn remote_mcp_update_settings(
        &self,
        body: Value,
    ) -> Result<Value, crate::api::RemoteMcpHttpError> {
        self.inner
            .remote_mcp
            .update_settings(Arc::new(self.clone()), body)
            .await
    }
    async fn remote_mcp_create_grant(
        &self,
        body: Value,
    ) -> Result<Value, crate::api::RemoteMcpHttpError> {
        self.inner.remote_mcp.create_grant(body).await
    }
    async fn remote_mcp_revoke_grant(
        &self,
        grant_id: &str,
    ) -> Result<Value, crate::api::RemoteMcpHttpError> {
        self.inner.remote_mcp.revoke_grant(grant_id).await
    }
    async fn remote_mcp_revoke_all(&self) -> Result<Value, crate::api::RemoteMcpHttpError> {
        self.inner.remote_mcp.revoke_all().await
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
        Some(self.inner.forge.clone())
    }
    fn serves_forge(&self) -> bool {
        self.inner.forge.serves_forge()
    }
    fn serves_secrets(&self) -> bool {
        Host::serves_secrets(self)
    }
    fn serves_slack_channel(&self) -> bool {
        crate::channels::slack_runtime::runtime(self).is_some_and(|rt| rt.serves())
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
    fn code_joins(&self) -> Vec<goat2_contracts::CodeJoinRequest> {
        let sched = self.inner.sched.clone();
        self.code_join_state()
            .waiting(&self.inner.opts.data_dir, Arc::new(move || sched.touch()))
    }
    fn memory(&self) -> Option<Arc<crate::memory::MemoryService>> {
        Some(self.inner.memory.clone())
    }
    fn remote_update(&self) -> Option<Arc<crate::remote_update::RemoteUpdateCoordinator>> {
        Some(self.remote_update())
    }
    fn remote_update_executor(
        &self,
    ) -> Arc<dyn crate::remote_update_dispatch::RemoteUpdateExecutor> {
        self.remote_update_executor()
    }
    fn watch_memory_status(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::MemoryStatusSnapshot>> {
        Some(self.inner.memory.watch_status())
    }
    fn peer_device_id(&self, pen_node_id: &str) -> Option<String> {
        let links = self
            .inner
            .pen_links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()?;
        links
            .bound_members()
            .into_iter()
            .find(|(nid, _, _)| nid == pen_node_id)
            .map(|(_, dev, _)| dev)
    }
    fn peer_dialer(&self) -> Option<Arc<dyn crate::mcp::remote_dispatch::PeerDialer>> {
        self.inner.remote_dispatch.current_dialer()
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
    #[allow(clippy::result_large_err)]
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
        self.inner.bots.lock().expect("bots").clone()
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
            self.inner.remote_dispatch.view_thread(self, thread_id),
        ))
    }
    fn open_remote_thread_view(&self) -> Option<Box<dyn crate::api::RemoteThreadView>> {
        Some(Box::new(self.inner.remote_dispatch.open_remote_view(self)))
    }
    fn thread_child_machines(
        &self,
        thread_id: &ThreadId,
        devices: &[String],
    ) -> Vec<serde_json::Value> {
        self.inner
            .remote_dispatch
            .thread_child_machines(self, thread_id, devices)
    }
    fn mesh_bound_devices(&self) -> Vec<String> {
        self.inner
            .pen_links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|links| links.bound_devices(64))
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
        if let Some(links) = self.inner.pen_links.lock().expect("pen links").clone() {
            links.disconnect_ui(conn_id);
        }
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
        match &self.inner.projects {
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

    fn watch_appearance(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::ClientAppearanceSettings>> {
        Some(self.inner.appearance.watch_client())
    }

    fn watch_computer_use_state(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::ComputerUseControlState>> {
        Some(self.inner.computer_use_state.subscribe())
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
    fn main_bot_model_chosen_by_person(&self) -> Option<bool> {
        let bot = self
            .inner
            .bots
            .lock()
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
        Some(self.inner.browser_preview_frames.clone())
    }

    fn watch_inbox(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<crate::core::inbox_feed::InboxState>> {
        self.inner.inbox_feed.watch()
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
            screen_relay_ready: self.inner.screen_relay.serves()
                && self.inner.screen_relay.is_attached(),
            provider_routes: self.inner.providers.routes(),
            git_text_generation: crate::git_text::ready(self),
            folders_not_responding: crate::core::folders_not_responding(),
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
            .fleet_observers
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
            .fleet_observers
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let pen_guard = self
            .inner
            .pen_links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|links| links.acquire_observer());
        Some(Box::new(FleetObserverGuard {
            count: Arc::clone(&self.inner.fleet_observers),
            pen_links: Arc::clone(&self.inner.pen_links),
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
        Some(self.inner.storage_cleanup.watch_run())
    }

    fn watch_artifacts(
        &self,
    ) -> Option<tokio::sync::broadcast::Receiver<crate::api::ArtifactUpdate>> {
        self.artifact_store()
            .map(|_| self.inner.artifact_updates.subscribe())
    }

    fn this_machine(&self) -> Option<goat2_contracts::MachineRef> {
        self.inner.machine.get()?.as_ref().ok().cloned()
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
        self.inner.remote_links.get().map(|links| links.hub())
    }

    fn overflow_trigger(&self) -> Option<Arc<crate::ws::OverflowTrigger>> {
        self.inner.overflow_trigger.get().cloned()
    }

    fn phones(&self) -> Option<Arc<crate::phones::Phones>> {
        self.inner.phones.get().cloned()
    }

    fn screen_relay(&self) -> Option<Arc<crate::screen::relay::TabRelay>> {
        Some(self.inner.screen_relay.clone())
    }

    fn fleet(&self) -> Option<Result<goat2_contracts::FleetSnapshot, String>> {
        let machine = match self.inner.machine.get()? {
            Ok(machine) => machine.clone(),
            Err(reason) => return Some(Err(reason.clone())),
        };
        let status = crate::api::WsHost::host_status(self)?;
        let folders_not_responding = status.folders_not_responding;
        let reading = self
            .inner
            .fleet_reading
            .lock()
            .expect("fleet reading")
            .clone();
        let sample = reading
            .and_then(|reading| {
                goat2_fleet::host_sample(&reading, status.pressure, status.disk, status.admission)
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
        if let Some(links) = self.inner.pen_links.lock().expect("pen links").clone() {
            snapshot.relay = links.fleet_relay_usage();
            for remote in links.fleet_machines() {
                if remote.status.machine.node_id != machine.node_id {
                    snapshot.machines.push(remote);
                }
            }
        }
        // alerts only the host knows: refused mesh hellos (R-D S16), sorted by key
        snapshot.alerts = self.inner.identity_alerts.list();
        Some(Ok(snapshot))
    }

    fn fleet_usage(&self) -> Option<Result<Vec<goat2_contracts::FleetMachineUsage>, String>> {
        let machine = match self.inner.machine.get()? {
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
        if let Some(links) = self.inner.pen_links.lock().expect("pen links").clone() {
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
        let setting = self.inner.settings.get().lan_connections;
        Some(self.inner.lan.status(setting, std::time::Instant::now()))
    }

    fn watch_lan_connections(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        goat2_host_kit::lan_switch::HOST_DRIVES_SWITCH.then(|| self.inner.lan.subscribe())
    }

    fn current_providers(&self) -> crate::providers::ProviderList {
        self.inner.providers.current()
    }

    fn stalled_ms_since(&self, since: std::time::Instant) -> u64 {
        self.inner.stall.stalled_ms_since(since)
    }

    fn terminals(&self) -> Option<Arc<crate::terminal::TerminalService>> {
        Some(self.inner.terminals.clone())
    }

    fn checkpoints(&self) -> Option<Arc<crate::checkpoint::CheckpointService>> {
        Some(self.inner.checkpoints.clone())
    }

    fn watch_usage(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::UsageLedgerSnapshot>> {
        Some(self.inner.usage_ledger.subscribe())
    }

    fn usage_has_scanned(&self) -> Option<bool> {
        Some(self.inner.usage_ledger.has_scanned())
    }

    async fn query_usage(&self, refresh: bool) -> Option<goat2_contracts::UsageLedgerSnapshot> {
        Some(self.inner.usage_ledger.query(refresh).await)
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
        Some(snapshot)
    }

    fn assets(&self) -> Option<Arc<crate::assets::AssetService>> {
        Some(self.inner.assets.clone())
    }

    fn uploads(&self) -> Option<Arc<crate::assets::uploads::AttachmentUploads>> {
        Some(self.inner.uploads.clone())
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
        self.inner.cursor.subscribe(thread_id)
    }
}

/// C5-47: list the always-allowed desktop apps of `thread_id` (reserved read, boxed off the
/// command dispatcher stack).
async fn list_computer_use_apps(host: &Host, thread_id: ThreadId) -> CommandReply {
    let Some(desk) = host.cua_desk().cloned() else {
        return Err(command_error(
            Reason::NotAvailable,
            "computer use apps are not available on this host",
        ));
    };
    let tid = thread_id.clone();
    let apps = tokio::task::spawn_blocking(move || desk.always_allowed_apps(&tid))
        .await
        .map_err(|_| command_error(Reason::Internal, "could not read computer use apps"))?
        .map_err(|err| match err {
            crate::cua::desk::DeskError::NotFound => command_error(
                Reason::ThreadNotFound,
                format!("thread {thread_id} not found"),
            ),
            crate::cua::desk::DeskError::Unavailable => command_error(
                Reason::NotAvailable,
                "computer use apps are not available on this host",
            ),
            crate::cua::desk::DeskError::Conflict | crate::cua::desk::DeskError::Store(_) => {
                command_error(Reason::Internal, "could not read computer use apps")
            }
        })?;
    Ok(CommandValue {
        computer_use_apps: Some(goat2_contracts::ComputerUseApps {
            thread_id,
            apps: apps
                .into_iter()
                .map(|app| goat2_contracts::ComputerUseApp { app })
                .collect(),
        }),
        ..CommandValue::default()
    })
}

/// C5-47: revoke an always-allowed desktop app of `thread_id` (keyed UI-only write, idempotent on
/// absent grants, boxed off the `execute_2` stack).
async fn revoke_computer_use_app(host: &Host, thread_id: ThreadId, app: String) -> Executed {
    let Some(desk) = host.cua_desk().cloned() else {
        return Err(Refused::passing(
            Reason::NotAvailable,
            "computer use apps are not available on this host",
        ));
    };
    let tid = thread_id.clone();
    let apps = tokio::task::spawn_blocking(move || desk.revoke(&tid, &app))
        .await
        .map_err(|_| Refused::passing(Reason::Internal, "could not revoke computer use app"))?
        .map_err(|err| match err {
            crate::cua::desk::DeskError::NotFound => Refused::passing(
                Reason::ThreadNotFound,
                format!("thread {thread_id} not found"),
            ),
            crate::cua::desk::DeskError::Unavailable => Refused::passing(
                Reason::NotAvailable,
                "computer use apps are not available on this host",
            ),
            crate::cua::desk::DeskError::Conflict => Refused {
                error: CommandError {
                    code: goat2_contracts::AgentSurfaceErrorCode::Conflict,
                    reason: "conflict".to_owned(),
                    message: "thread changed while revoking computer use app; retry".to_owned(),
                    retryable: true,
                    details: None,
                },
                passing: true,
                reconcile_fork: false,
            },
            crate::cua::desk::DeskError::Store(_) => {
                Refused::passing(Reason::Internal, "could not revoke computer use app")
            }
        })?;
    Ok(CommandValue {
        computer_use_apps: Some(goat2_contracts::ComputerUseApps {
            thread_id,
            apps: apps
                .into_iter()
                .map(|app| goat2_contracts::ComputerUseApp { app })
                .collect(),
        }),
        ..CommandValue::default()
    })
}

/// G37: zero-TCC-prompt desktop apps & visible windows listing for the composer `@` picker
/// (reserved read, boxed off the command dispatcher stack).
async fn list_desktop_apps(host: &Host, thread_id: Option<ThreadId>) -> CommandReply {
    if !host.serves_desktop_apps() {
        return Err(command_error(
            Reason::NotAvailable,
            "desktop apps listing is not available on this host",
        ));
    }
    let desk = host.cua_desk().cloned();
    let provider = host.desktop_apps_provider().cloned();
    let settings = host.inner.settings.get();
    let computer_use_disabled_by_setting = !settings.computer_use_enabled
        || settings
            .disabled_built_in_skills
            .iter()
            .any(|s| s == "computer-use");
    let has_app_engine = host.inner.opts.app_engine.is_some();
    let computer_use_enabled = has_app_engine && !computer_use_disabled_by_setting;
    let home_dir = host.inner.opts.skills_home_dir.clone();
    let assets = host.inner.assets.clone();

    let listing = tokio::task::spawn_blocking(move || {
        let always_allowed = match (&desk, &thread_id) {
            (Some(d), Some(tid)) => d.always_allowed_apps(tid).unwrap_or_default(),
            _ => Vec::new(),
        };
        let ctx = crate::cua::desktop_apps::ListDesktopAppsContext {
            thread_id,
            always_allowed_apps: &always_allowed,
            computer_use_enabled,
            computer_use_disabled_by_setting,
            has_app_engine,
            home_dir: home_dir.as_deref(),
        };
        let mut listing = crate::cua::desktop_apps::list_desktop_apps(&ctx, provider.as_deref());
        crate::cua::desktop_apps::enrich_desktop_app_icons(&mut listing.apps, &assets);
        listing
    })
    .await
    .map_err(|_| command_error(Reason::Internal, "could not list desktop apps"))?;

    Ok(CommandValue {
        desktop_apps: Some(listing),
        ..CommandValue::default()
    })
}

/// Lane CM-5: resolves a native desktop app icon (`.app` path, bundle/app id, or display name)
/// without triggering OS permission prompts, caches bounded 64x64 PNGs under
/// `<dataDir>/cache/native-app-icons/`, and mints a `/api/assets/{token}/native-app-icon.png` URL.
async fn native_app_icon_url(host: &Host, app: goat2_contracts::NativeAppIconRef) -> CommandReply {
    let assets = host.inner.assets.clone();
    let provider = host.desktop_apps_provider().cloned();
    let home_dir = host.inner.opts.skills_home_dir.clone();

    let minted = tokio::task::spawn_blocking(move || {
        let bundle_path = crate::cua::desktop_apps::find_app_bundle_path(
            &app,
            home_dir.as_deref(),
            provider.as_deref(),
        )
        .ok_or(crate::assets::AssetError::NotFound)?;
        assets.mint_native_app_icon_for_bundle(&bundle_path, true)
    })
    .await
    .map_err(|_| command_error(Reason::Internal, "native app icon lookup did not finish"))?;

    match minted {
        Ok(url) => Ok(CommandValue {
            asset_url: Some(url),
            ..CommandValue::default()
        }),
        Err(crate::assets::AssetError::Outside | crate::assets::AssetError::InvalidId) => Err(
            command_error(Reason::InvalidRequest, "invalid native app bundle path"),
        ),
        Err(crate::assets::AssetError::NotFound) => Err(command_error(
            Reason::AttachmentNotFound,
            "native app icon was not found",
        )),
        Err(_) => Err(command_error(
            Reason::Internal,
            "could not resolve native app icon",
        )),
    }
}

/// `handoff_take_over`: validates the thread, open request, and `Handoff` kind (failing closed),
/// yields any active agent screen/cursor/device automation for the thread while keeping the open
/// handoff request open until the person resolves it, and returns the structured takeover result.
async fn handoff_take_over(
    host: &Host,
    thread_id: &goat2_contracts::ThreadId,
    request_id: &goat2_contracts::RequestId,
) -> CommandReply {
    let target = {
        let fold = host.inner.store.fold(thread_id).ok_or_else(|| {
            command_error(
                Reason::ThreadNotFound,
                format!("thread {thread_id} not found"),
            )
        })?;
        let request = fold
            .open_requests
            .iter()
            .find(|q| q.request_id == *request_id)
            .ok_or_else(|| command_error(Reason::RequestNotFound, "request is not open"))?;
        if request.kind != goat2_contracts::RequestKind::Handoff {
            return Err(command_error(
                Reason::InvalidRequest,
                "only a handoff request can be taken over",
            ));
        }
        request.handoff.as_ref().map(|h| h.target.clone())
    };
    // Cancel any in-flight screen cell and hide active browser/desktop cursor phases for the
    // thread so the person takes clean control without triggering a host-wide emergency stop.
    host.inner.screen.cancel(thread_id.as_str());
    if let Some(engine) = host.inner.opts.app_engine.as_ref() {
        engine.clear_thread_cursors(thread_id.as_str());
    }
    if matches!(
        target.as_ref(),
        Some(goat2_contracts::HandoffTarget::Unknown(u))
            if matches!(u.kind(), "phone" | "device")
    ) {
        host.inner.devices.release_thread(thread_id.as_str()).await;
    }
    Ok(CommandValue {
        handoff_take_over: Some(goat2_contracts::HandoffTakeOverResult {
            request_id: request_id.clone(),
            target,
            taken_over: true,
        }),
        ..CommandValue::default()
    })
}

impl Host {
    /// Immediately halts all active computer-use sessions and leases on this host (e.g., on
    /// physical Esc or Stop all) and requires explicit human resume before automation continues.
    pub async fn emergency_stop_computer_use(&self, reason: &str) -> Vec<ThreadId> {
        let normalized = if reason.trim().is_empty() {
            crate::cua::leases::EMERGENCY_STOP_ESC_REASON.to_owned()
        } else {
            reason.trim().to_owned()
        };
        let (mut halted, state) = match self.inner.opts.app_engine.as_ref() {
            Some(engine) => {
                let halted = engine.emergency_stop_all(&normalized).await;
                (halted, engine.control_state())
            }
            None => {
                let stopped_at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64);
                (
                    Vec::new(),
                    goat2_contracts::ComputerUseControlState {
                        emergency_stopped: true,
                        reason: Some(normalized),
                        stopped_at: Some(stopped_at),
                    },
                )
            }
        };
        let halted_phone_threads = self.inner.devices.emergency_stop_physical_sessions().await;
        for tid in halted_phone_threads {
            let tid = ThreadId::new(tid);
            if !halted.contains(&tid) {
                halted.push(tid);
            }
        }
        if let Some(phone_engine) = self.inner.opts.phone_engine.as_ref() {
            let _ = phone_engine.emergency_stop_all().await;
        }
        let _ = self.inner.computer_use_state.send_replace(state);
        halted
    }

    /// Explicitly resumes computer use on this host after an emergency stop.
    pub async fn resume_computer_use_emergency_stop(&self) -> bool {
        let (resumed, state) = match self.inner.opts.app_engine.as_ref() {
            Some(engine) => {
                let resumed = engine.resume_emergency_stop().await;
                (resumed, engine.control_state())
            }
            None => (
                self.inner.computer_use_state.borrow().emergency_stopped,
                goat2_contracts::ComputerUseControlState::default(),
            ),
        };
        let _ = self.inner.computer_use_state.send_replace(state);
        resumed
    }

    /// Notifies the computer-use engine of OS session lock/unlock transitions.
    pub async fn on_computer_use_session_lock(&self, locked: bool, reasons: &[String]) {
        if let Some(engine) = self.inner.opts.app_engine.as_ref() {
            engine.on_session_lock(locked, reasons).await;
        }
    }

    /// Invalidates any cached computer-use readiness answer so the next check probes live.
    pub fn invalidate_computer_use_readiness(&self) {
        if let Some(engine) = self.inner.opts.app_engine.as_ref() {
            engine.invalidate_readiness();
        }
    }

    /// Live computer-use activity and safety state snapshot.
    pub fn cua_activity_state(&self) -> crate::screen::app_port::CuaActivityState {
        if let Some(engine) = self.inner.opts.app_engine.as_ref() {
            let mut state = engine.cua_activity_state();
            if state.audit_error.is_none() {
                state.audit_error = self.cua_desk().and_then(|desk| desk.audit_error_code());
            }
            return state;
        }
        let emergency_stopped = self.inner.computer_use_state.borrow().emergency_stopped;
        crate::screen::app_port::CuaActivityState {
            active: false,
            emergency_stopped,
            session_locked: false,
            escape_tap_available: crate::cua::permissions::input_monitoring_granted(),
            audit_error: self.cua_desk().and_then(|desk| desk.audit_error_code()),
        }
    }

    /// Subscribes to live computer-use activity and safety state transitions.
    pub fn watch_cua_activity(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<crate::screen::app_port::CuaActivityState>> {
        self.inner
            .opts
            .app_engine
            .as_ref()
            .and_then(|engine| engine.watch_cua_activity())
    }

    /// Probes live computer-use permissions through the cryptographically verified helper/driver
    /// and syncs the probed Input Monitoring status back into the engine's live activity state.
    pub async fn read_computer_use_permissions(&self) -> goat2_contracts::ComputerUsePermissions {
        let enabled = self.inner.settings.get().computer_use_enabled;
        let busy = crate::cua::driver::is_helper_busy();
        let (launch, diagnostic) =
            crate::cua::status::resolve_launch_for(&self.inner.opts.data_dir, busy).await;
        let audit_diagnostic = self.cua_desk().and_then(|desk| desk.audit_diagnostic());
        let diagnostic = match (audit_diagnostic, diagnostic) {
            (Some(audit), Some(helper)) => Some(format!("{audit}; {helper}")),
            (a, b) => a.or(b),
        };
        let has_helper = launch.as_ref().is_some_and(|l| l.helper.is_some());
        let probed =
            crate::cua::status::read_with_meta_and_input_monitoring(launch, enabled, diagnostic)
                .await;
        if let Some(engine) = self.inner.opts.app_engine.as_ref() {
            if let Some(avail) = probed.input_monitoring {
                engine.update_escape_tap_available(avail);
            } else if has_helper || !cfg!(target_os = "macos") {
                engine.update_escape_tap_available(false);
            }
        }
        let mut perms = probed.permissions;
        if probed.secure_desktop && perms.diagnostic_reason.is_none() {
            perms.diagnostic_reason = Some(
                "Windows secure desktop / lock screen active; computer use is paused until the Default desktop returns."
                    .to_owned(),
            );
        }
        let app_diag = self.screen_app_diagnostic(&ThreadId::new("_host")).await;
        if perms.diagnostic_reason.is_none() && !app_diag.available && !app_diag.message.is_empty()
        {
            perms.diagnostic_reason = Some(app_diag.message);
        }
        perms
    }

    /// Structured diagnostic explaining why `screen.app()` is or is not available on this host.
    pub async fn screen_app_diagnostic(
        &self,
        thread: &ThreadId,
    ) -> crate::screen::app_port::AppAvailabilityDiagnostic {
        let settings = self.inner.settings.get();
        if !settings.computer_use_enabled {
            return crate::screen::app_port::AppAvailabilityDiagnostic {
                available: false,
                reason: crate::screen::app_port::AppAvailabilityReason::DisabledInSettings,
                code: "computer_use_disabled".to_owned(),
                message: "Computer use is turned off in Settings > Computer use.".to_owned(),
                next_step: Some(
                    "Turn on Computer Use in Settings > Computer use, then try again.".to_owned(),
                ),
            };
        }
        let Some(engine) = self.inner.opts.app_engine.as_ref() else {
            let state = self.inner.computer_use_state.borrow().clone();
            if state.emergency_stopped {
                return crate::screen::app_port::AppAvailabilityDiagnostic {
                    available: false,
                    reason: crate::screen::app_port::AppAvailabilityReason::EmergencyStopped,
                    code: "computer_use_emergency_stopped".to_owned(),
                    message: state.reason.unwrap_or_else(|| {
                        crate::cua::leases::EMERGENCY_STOP_ESC_REASON.to_owned()
                    }),
                    next_step: Some(
                        "Resume computer use explicitly before making a new request.".to_owned(),
                    ),
                };
            }
            return crate::screen::app_port::AppAvailabilityDiagnostic {
                available: false,
                reason: crate::screen::app_port::AppAvailabilityReason::DriverUnavailable,
                code: "computer_use_driver_missing".to_owned(),
                message: "No desktop app engine is configured on this host.".to_owned(),
                next_step: Some(
                    "Install a GOAT 2 build that includes computer use, then try again.".to_owned(),
                ),
            };
        };
        engine.availability_diagnostic(thread).await
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Host {
    pub fn set_machine_for_test(&self, machine: goat2_contracts::MachineRef) {
        let _ = self.inner.machine.set(Ok(machine));
    }
}

/// How a code join command failed, as a command error.
fn code_join_error(e: crate::code_join::CodeJoinError) -> goat2_contracts::CommandError {
    match e {
        crate::code_join::CodeJoinError::Invalid(m) => command_error(Reason::InvalidRequest, m),
        crate::code_join::CodeJoinError::Unavailable(m) => command_error(Reason::NotAvailable, m),
        crate::code_join::CodeJoinError::UnknownJoin => command_error(
            Reason::InvalidRequest,
            "No code join with that id is waiting here (it ended or was abandoned).",
        ),
    }
}

#[cfg(test)]
mod dedupe_tests {

    use super::*;

    #[tokio::test]
    async fn onboarding_skipped_main_send_is_refused_before_attachments() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let main = host
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == goat2_contracts::BotRole::Main)
            .unwrap();
        host.inner
            .appearance
            .update_preferences(
                serde_json::from_value(
                    serde_json::json!({"onboardingStartedAt":"2026-12-05T00:00:00Z"}),
                )
                .unwrap(),
            )
            .unwrap();
        let frame = serde_json::from_value(serde_json::json!({"type":"send_input","reqId":"r","clientRequestId":"onboarding-send","threadId":main.session_thread_id,"text":"hello","mode":"followup","attachments":[{"type":"file","id":"missing","name":"missing.txt","mimeType":"text/plain","sizeBytes":1}]})).unwrap();
        let error = host.command(frame).await.unwrap_err();
        assert_eq!(error.reason, "not_allowed");
        assert!(
            host.inner
                .store
                .read_after(&main.session_thread_id, 0)
                .unwrap()
                .iter()
                .all(|l| !matches!(l.event, LogEvent::InputAccepted(_)))
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn onboarding_main_send_compatibility_and_unreadable_preferences() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;

        for case in [
            "legacy",
            "same",
            "alternate",
            "unreadable",
            "other",
            "history",
        ] {
            let dir = tempfile::tempdir().unwrap();
            if case == "unreadable" {
                std::fs::create_dir_all(dir.path().join("settings")).unwrap();
                std::fs::write(dir.path().join("settings/client.json"), b"not json").unwrap();
            }
            let (store, _) = LaneAStore::open(dir.path()).unwrap();
            let host = Host::open(
                HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
                Arc::new(store),
                Arc::new(FakeEngine::new(FakeScript::default())),
                StallRecorder::open(dir.path()).unwrap(),
            )
            .unwrap();
            host.start(&[]).await.unwrap();
            let main = host
                .bots_snapshot()
                .into_iter()
                .find(|b| b.role == goat2_contracts::BotRole::Main)
                .unwrap();
            if case == "history" {
                let first = serde_json::from_value(serde_json::json!({"type":"send_input","reqId":"first","clientRequestId":"first","threadId":main.session_thread_id,"text":"hello","mode":"followup"})).unwrap();
                host.command(first).await.unwrap();
            }
            if case != "legacy" && case != "unreadable" {
                host.inner
                    .appearance
                    .update_preferences(
                        serde_json::from_value(
                            serde_json::json!({"onboardingStartedAt":"2026-12-05T00:00:00Z"}),
                        )
                        .unwrap(),
                    )
                    .unwrap();
            }
            if case == "same" || case == "alternate" {
                let mut selection = main.default_model_selection.clone();
                if case == "alternate" {
                    selection.model = "another-model".into();
                }
                let update = serde_json::from_value(serde_json::json!({
                    "type":"update_bot", "reqId":"update", "clientRequestId":"update",
                    "botId":main.bot_id, "defaultModelSelection":selection
                }))
                .unwrap();
                host.command(update).await.unwrap();
            }
            let thread = if case == "other" {
                let start = serde_json::from_value(serde_json::json!({"type":"start_thread","reqId":"start","clientRequestId":"start","kind":"user","cwd":"/tmp","modelSelection":{"instanceId":"codex","model":"test-model"}})).unwrap();
                host.command(start).await.unwrap().thread_id.unwrap()
            } else {
                main.session_thread_id
            };
            let frame = serde_json::from_value(serde_json::json!({"type":"send_input","reqId":"r","clientRequestId":"send","threadId":thread,"text":"hello","mode":"followup"})).unwrap();
            let result = host.command(frame).await;
            // A corrupt client.json is never a welcome in progress: the main bot keeps working.
            if case == "history" {
                assert_eq!(result.unwrap_err().reason, "not_allowed");
            } else {
                assert!(result.is_ok(), "{case}: {result:?}");
            }
            host.shutdown().await;
        }
    }

    #[tokio::test]
    async fn onboarding_interrupted_first_settings_write_does_not_block_main_sends_after_restart() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;

        let dir = tempfile::tempdir().unwrap();
        let open = || {
            let (store, _) = LaneAStore::open(dir.path()).unwrap();
            Host::open(
                HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
                Arc::new(store),
                Arc::new(FakeEngine::new(FakeScript::default())),
                StallRecorder::open(dir.path()).unwrap(),
            )
            .unwrap()
        };
        let host = open();
        host.start(&[]).await.unwrap();
        crate::appearance::store::FAIL_NEXT_CLIENT_WRITE.with(|f| f.set(true));
        let started: goat2_contracts::ClientPreferencesPatch = serde_json::from_value(
            serde_json::json!({"onboardingStartedAt":"2026-12-05T00:00:00Z"}),
        )
        .unwrap();
        assert!(host.inner.appearance.update_preferences(started).is_err());
        host.shutdown().await;
        // Release the thread store's lock before the restart opens it again.
        drop(host);

        let host = open();
        host.start(&[]).await.unwrap();
        assert!(host.inner.appearance.read_preferences().is_ok());
        let main = host
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == goat2_contracts::BotRole::Main)
            .unwrap();
        let frame = serde_json::from_value(serde_json::json!({"type":"send_input","reqId":"r","clientRequestId":"send","threadId":main.session_thread_id,"text":"hello","mode":"followup"})).unwrap();
        let result = host.command(frame).await;
        assert!(result.is_ok(), "{result:?}");
        host.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn workspace_record_scan_has_one_overall_deadline() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| {
            let output = goat2_host_testkit::git()
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        std::fs::write(repo.join("README"), "x").unwrap();
        git(&["add", "README"]);
        git(&["commit", "-m", "initial"]);
        let mut stuck_paths = Vec::new();
        for name in ["a-stuck", "b-stuck", "c-stuck"] {
            let path = dir.path().join(name);
            git(&["worktree", "add", "-b", name, path.to_str().unwrap()]);
            stuck_paths.push(path.canonicalize().unwrap());
        }
        let target = dir.path().join("z-target");
        git(&["worktree", "add", "-b", "target", target.to_str().unwrap()]);
        let data = dir.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let (store, _) = LaneAStore::open(&data).unwrap();
        let host = Host::open(
            HostOptions::new(data.clone(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let start = serde_json::from_value(serde_json::json!({"type":"start_thread","reqId":"start","clientRequestId":"scan-start","kind":"user","cwd":repo,"modelSelection":{"instanceId":"codex","model":"test-model"}})).unwrap();
        let id = host.command(start).await.unwrap().thread_id.unwrap();
        let frame = serde_json::from_value(serde_json::json!({"type":"change_thread_workspace","reqId":"scan","clientRequestId":"scan","threadId":id,"workspaceStrategy":{"type":"existing_worktree","worktreePath":target,"branch":"target"}})).unwrap();
        let stuck: Vec<_> = stuck_paths
            .iter()
            .map(|path| goat2_host_worktree::fs_gate::test_hooks::stick(path))
            .collect();
        let task_host = host.clone();
        let mut task = tokio::spawn(async move { task_host.command(frame).await });
        assert!(
            stuck[0].wait_entered(1, Duration::from_secs(10)),
            "first record was never probed"
        );
        let reply = tokio::time::timeout(
            2 * goat2_host_worktree::fs_gate::PROBE_TIMEOUT + Duration::from_secs(3),
            &mut task,
        )
        .await
        .expect("record scan exceeded its overall deadline")
        .unwrap()
        .unwrap_err();
        assert_eq!(reply.reason, "workspace_not_responding", "{reply:?}");
        assert!(reply.retryable);
        drop(stuck);
        host.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn workspace_target_rejects_unresponsive_with_retryable_error() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("stuck-target");
        std::fs::create_dir(&target).unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let start = serde_json::from_value(serde_json::json!({"type":"start_thread","reqId":"start","clientRequestId":"stuck-start","kind":"user","cwd":dir.path(),"modelSelection":{"instanceId":"codex","model":"test-model"}})).unwrap();
        let id = host.command(start).await.unwrap().thread_id.unwrap();
        let missing = dir.path().join("missing");
        let missing_strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(
            serde_json::json!({"type":"existing_worktree","worktreePath":missing}),
        )
        .unwrap();
        let missing_frame: Command = serde_json::from_value(serde_json::json!({"type":"change_thread_workspace","reqId":"missing","clientRequestId":"phone-missing","threadId":id,"workspaceStrategy":missing_strategy})).unwrap();
        assert_eq!(
            authorize_phone_workspace_change(&host, &missing_frame)
                .await
                .unwrap_err()
                .reason,
            "invalid_request"
        );
        assert_eq!(
            change_thread_workspace(&host, &id, missing_strategy, None, None, false)
                .await
                .unwrap_err()
                .error
                .reason,
            "invalid_request"
        );
        let strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(
            serde_json::json!({"type":"existing_worktree","worktreePath":target}),
        )
        .unwrap();
        let frame: Command = serde_json::from_value(serde_json::json!({"type":"change_thread_workspace","reqId":"r","clientRequestId":"phone-r","threadId":id,"workspaceStrategy":strategy})).unwrap();
        let _stuck = goat2_host_worktree::fs_gate::test_hooks::stick(&target);
        let phone = authorize_phone_workspace_change(&host, &frame)
            .await
            .unwrap_err();
        assert_eq!(phone.reason, "workspace_not_responding", "{phone:?}");
        assert!(phone.retryable);
        let local = change_thread_workspace(&host, &id, strategy, None, None, false)
            .await
            .unwrap_err()
            .error;
        assert_eq!(local.reason, "workspace_not_responding", "{local:?}");
        assert!(local.retryable);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn known_workspace_rejects_relative_paths_and_files() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, "x").unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        for (key, cwd) in [
            ("directory", dir.path().to_path_buf()),
            ("current", std::env::current_dir().unwrap()),
        ] {
            let frame = serde_json::from_value(serde_json::json!({"type":"start_thread","reqId":key,"clientRequestId":key,"kind":"user","cwd":cwd,"modelSelection":{"instanceId":"codex","model":"test-model"}})).unwrap();
            host.command(frame).await.unwrap();
        }
        assert!(
            crate::forge::ws::inside_known_workspace(&host, dir.path())
                .await
                .unwrap()
        );
        assert!(
            !crate::forge::ws::inside_known_workspace(&host, std::path::Path::new("."))
                .await
                .unwrap()
        );
        assert!(
            !crate::forge::ws::inside_known_workspace(&host, &file)
                .await
                .unwrap()
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn matching_thread_checkout_warns_on_resolution_failure_without_paths() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::io::Write;

        #[derive(Clone)]
        struct Capture(Arc<std::sync::Mutex<Vec<u8>>>);
        impl Write for Capture {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let start = serde_json::from_value(serde_json::json!({
            "type":"start_thread", "reqId":"start", "clientRequestId":"warning-test", "kind":"user",
            "modelSelection":{"instanceId":"codex", "model":"test-model"}
        }))
        .unwrap();
        let id = host.command(start).await.unwrap().thread_id.unwrap();
        let capture = Capture(Arc::default());
        let writer = capture.clone();
        let subscriber = tracing::Dispatch::new(
            tracing_subscriber::fmt()
                .with_ansi(false)
                .with_writer(move || writer.clone())
                .finish(),
        );
        for root in [
            dir.path().join("missing-secret-path"),
            dir.path().to_path_buf(),
        ] {
            let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(serde_json::json!({
                "mode":"local", "root":root, "worktreePath":null, "branch":"main", "baseRef":null, "managed":false, "preparation":null
            })).unwrap();
            host.append(
                &id,
                vec![crate::worktree::wiring::workspace_changed(workspace)],
            )
            .unwrap();
            capture.0.lock().unwrap().clear();
            {
                let _guard = tracing::dispatcher::set_default(&subscriber);
                assert!(
                    matching_thread_checkout(&host, Some(&id), Some(dir.path()))
                        .await
                        .is_none()
                );
            }
            let output = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
            assert!(
                output.contains("could not determine thread checkout"),
                "missing warning: {output}"
            );
            assert!(output.contains(id.as_str()));
            assert!(!output.contains(&root.to_string_lossy().to_string()));
        }
        let other_repo = dir.path().join("other-repo");
        std::fs::create_dir(&other_repo).unwrap();
        assert!(
            goat2_host_testkit::git()
                .current_dir(&other_repo)
                .args(["init", "-q"])
                .status()
                .unwrap()
                .success()
        );
        let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(serde_json::json!({
            "mode":"local", "root":other_repo, "worktreePath":null, "branch":"main", "baseRef":null, "managed":false, "preparation":null
        })).unwrap();
        host.append(
            &id,
            vec![crate::worktree::wiring::workspace_changed(workspace)],
        )
        .unwrap();
        capture.0.lock().unwrap().clear();
        {
            let _guard = tracing::dispatcher::set_default(&subscriber);
            assert!(
                matching_thread_checkout(&host, Some(&id), Some(dir.path()))
                    .await
                    .is_none()
            );
        }
        assert!(
            capture.0.lock().unwrap().is_empty(),
            "an unrelated checkout is not a resolution failure"
        );
        host.shutdown().await;
    }

    #[test]
    fn every_memory_wire_variant_uses_the_memory_dispatcher() {
        let fixtures = [
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_list_files.json"
            ),
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_read_file.json"
            ),
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_write_file.json"
            ),
            include_str!("../../../goat2-contracts/tests/fixtures/client_frame/memory_search.json"),
            include_str!("../../../goat2-contracts/tests/fixtures/client_frame/memory_forget.json"),
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_sync_now.json"
            ),
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_compact.json"
            ),
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_rebuild_index.json"
            ),
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_dream_now.json"
            ),
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_cancel_dream.json"
            ),
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_dream_pending.json"
            ),
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_dream_resolve.json"
            ),
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_turn_receipt.json"
            ),
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_approve_pending_l1.json"
            ),
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_reject_pending_l1.json"
            ),
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_list_history_runs.json"
            ),
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_revert_run.json"
            ),
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_remove_file.json"
            ),
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_semantic_action.json"
            ),
            include_str!(
                "../../../goat2-contracts/tests/fixtures/client_frame/memory_effective_prompt.json"
            ),
        ];
        for fixture in fixtures {
            let frame: Command = serde_json::from_str(fixture).unwrap();
            assert_eq!(execute_part(&frame), 11, "{frame:?}");
        }
    }

    #[tokio::test]
    async fn memory_rebuild_does_not_delay_existing_thread_input() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let start = serde_json::from_value(serde_json::json!({
            "type":"start_thread", "reqId":"start", "clientRequestId":"memory-latency-start",
            "kind":"user", "modelSelection":{"instanceId":"codex", "model":"test-model"}
        }))
        .unwrap();
        let id = host.command(start).await.unwrap().thread_id.unwrap();
        let other_start = serde_json::from_value(serde_json::json!({
            "type":"start_thread", "reqId":"other-start", "clientRequestId":"memory-latency-other-start",
            "kind":"user", "modelSelection":{"instanceId":"codex", "model":"test-model"}
        })).unwrap();
        let other_id = host.command(other_start).await.unwrap().thread_id.unwrap();
        let key = "memory-latency-search";
        let frame: Command = serde_json::from_value(serde_json::json!({
            "type":"memory_rebuild_index", "reqId":"memory", "clientRequestId":key
        }))
        .unwrap();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        MEMORY_TEST_PAUSE.lock().unwrap().insert(
            key.into(),
            MergeTestPause {
                entered: entered_tx,
                release: release_rx,
            },
        );
        let memory_host = host.clone();
        let memory_frame = frame.clone();
        let memory = tokio::spawn(async move { memory_host.command(memory_frame).await });
        tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
            .await
            .unwrap()
            .unwrap();
        let send: Command = serde_json::from_value(serde_json::json!({
            "type":"send_input", "reqId":"send", "clientRequestId":"memory-latency-send",
            "threadId":id, "text":"hello", "mode":"followup"
        }))
        .unwrap();
        let other_send: Command = serde_json::from_value(serde_json::json!({
            "type":"send_input", "reqId":"other-send", "clientRequestId":"memory-latency-other-send",
            "threadId":other_id, "text":"hello other", "mode":"followup"
        })).unwrap();
        let measure = |command| async {
            let started = std::time::Instant::now();
            let result =
                tokio::time::timeout(std::time::Duration::from_millis(500), host.command(command))
                    .await;
            (started.elapsed(), result)
        };
        let ((elapsed, outcome), (other_elapsed, other_outcome)) =
            tokio::join!(measure(send), measure(other_send));
        eprintln!("memory contention: send={elapsed:?} other_thread_send={other_elapsed:?}");
        let receipt: Command = serde_json::from_value(serde_json::json!({
            "type":"memory_turn_receipt", "reqId":"receipt", "clientRequestId":"memory-latency-receipt",
            "threadId":id, "turnId":"turn"
        })).unwrap();
        let receipt_started = std::time::Instant::now();
        let receipt =
            tokio::time::timeout(std::time::Duration::from_millis(500), host.command(receipt))
                .await;
        eprintln!("receipt during rebuild: {:?}", receipt_started.elapsed());
        let conflict: Command = serde_json::from_value(serde_json::json!({
            "type":"memory_search", "reqId":"conflict", "clientRequestId":key, "query":"different"
        }))
        .unwrap();
        let conflict = tokio::time::timeout(
            std::time::Duration::from_millis(500),
            host.command(conflict),
        )
        .await;
        let retry_host = host.clone();
        let retry = tokio::spawn(async move { retry_host.command(frame).await });
        let _ = release_tx.send(());
        let first = memory.await.unwrap();
        let repeated = retry.await.unwrap();
        assert!(
            outcome.is_ok(),
            "input was blocked by the memory command for 500ms"
        );
        outcome.unwrap().unwrap();
        other_outcome.unwrap().unwrap();
        receipt.unwrap().unwrap();
        assert_eq!(
            conflict.unwrap().unwrap_err().reason,
            "idempotency_conflict"
        );
        match (first, repeated) {
            (Ok(_), Ok(value)) => assert_eq!(value.deduped, Some(true)),
            (Err(first), Err(repeated)) => assert_eq!(first.reason, repeated.reason),
            other => panic!("retry did not share the original result: {other:?}"),
        }
        let lines = host.store().read_after(&id, 0).unwrap();
        assert!(lines.iter().any(|line| matches!(&line.event,
            LogEvent::InputAccepted(input) if input.client_request_id == "memory-latency-send")));
        host.shutdown().await;
    }

    #[tokio::test]
    async fn fleet_update_check_does_not_delay_existing_thread_input() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let start = serde_json::from_value(serde_json::json!({
            "type":"start_thread", "reqId":"start", "clientRequestId":"fleet-latency-start",
            "kind":"user", "modelSelection":{"instanceId":"codex", "model":"test-model"}
        }))
        .unwrap();
        let id = host.command(start).await.unwrap().thread_id.unwrap();
        let other_start = serde_json::from_value(serde_json::json!({
            "type":"start_thread", "reqId":"other-start", "clientRequestId":"fleet-latency-other-start",
            "kind":"user", "modelSelection":{"instanceId":"codex", "model":"test-model"}
        })).unwrap();
        let other_id = host.command(other_start).await.unwrap().thread_id.unwrap();
        let key = "fleet-latency-search";
        let frame: Command = serde_json::from_value(serde_json::json!({
            "type":"fleet_update_check", "reqId":"memory", "clientRequestId":key, "hosts":["missing-test-host"]
        }))
        .unwrap();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        MEMORY_TEST_PAUSE.lock().unwrap().insert(
            key.into(),
            MergeTestPause {
                entered: entered_tx,
                release: release_rx,
            },
        );
        let memory_host = host.clone();
        let memory_frame = frame.clone();
        let memory = tokio::spawn(async move { memory_host.command(memory_frame).await });
        tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
            .await
            .unwrap()
            .unwrap();
        let send: Command = serde_json::from_value(serde_json::json!({
            "type":"send_input", "reqId":"send", "clientRequestId":"fleet-latency-send",
            "threadId":id, "text":"hello", "mode":"followup"
        }))
        .unwrap();
        let other_send: Command = serde_json::from_value(serde_json::json!({
            "type":"send_input", "reqId":"other-send", "clientRequestId":"fleet-latency-other-send",
            "threadId":other_id, "text":"hello other", "mode":"followup"
        }))
        .unwrap();
        let measure = |command| async {
            let started = std::time::Instant::now();
            let result =
                tokio::time::timeout(std::time::Duration::from_millis(500), host.command(command))
                    .await;
            (started.elapsed(), result)
        };
        let ((elapsed, outcome), (other_elapsed, other_outcome)) =
            tokio::join!(measure(send), measure(other_send));
        eprintln!("memory contention: send={elapsed:?} other_thread_send={other_elapsed:?}");
        let receipt: Command = serde_json::from_value(serde_json::json!({
            "type":"memory_turn_receipt", "reqId":"receipt", "clientRequestId":"fleet-latency-receipt",
            "threadId":id, "turnId":"turn"
        })).unwrap();
        let receipt_started = std::time::Instant::now();
        let receipt =
            tokio::time::timeout(std::time::Duration::from_millis(500), host.command(receipt))
                .await;
        eprintln!("receipt during rebuild: {:?}", receipt_started.elapsed());
        let conflict: Command = serde_json::from_value(serde_json::json!({
            "type":"memory_search", "reqId":"conflict", "clientRequestId":key, "query":"different"
        }))
        .unwrap();
        let conflict = tokio::time::timeout(
            std::time::Duration::from_millis(500),
            host.command(conflict),
        )
        .await;
        let retry_host = host.clone();
        let retry = tokio::spawn(async move { retry_host.command(frame).await });
        let _ = release_tx.send(());
        let first = memory.await.unwrap();
        let repeated = retry.await.unwrap();
        assert!(
            outcome.is_ok(),
            "input was blocked by the memory command for 500ms"
        );
        outcome.unwrap().unwrap();
        other_outcome.unwrap().unwrap();
        receipt.unwrap().unwrap();
        assert_eq!(
            conflict.unwrap().unwrap_err().reason,
            "idempotency_conflict"
        );
        match (first, repeated) {
            (Ok(_), Ok(value)) => assert_eq!(value.deduped, Some(true)),
            (Err(first), Err(repeated)) => assert_eq!(first.reason, repeated.reason),
            other => panic!("retry did not share the original result: {other:?}"),
        }
        let lines = host.store().read_after(&id, 0).unwrap();
        assert!(lines.iter().any(|line| matches!(&line.event,
            LogEvent::InputAccepted(input) if input.client_request_id == "fleet-latency-send")));
        host.shutdown().await;
    }

    #[tokio::test]
    async fn memory_receipt_and_retry_during_cancelled_rebuild() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let key = "rebuild-cancellation-test";
        let frame: Command = serde_json::from_value(serde_json::json!({
            "type":"memory_rebuild_index", "reqId":"rebuild", "clientRequestId":key
        }))
        .unwrap();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        MEMORY_TEST_PAUSE.lock().unwrap().insert(
            key.into(),
            MergeTestPause {
                entered: entered_tx,
                release: release_rx,
            },
        );
        let first_host = host.clone();
        let first_frame = frame.clone();
        let first = tokio::spawn(async move { first_host.command(first_frame).await });
        tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
            .await
            .unwrap()
            .unwrap();
        let receipt: Command = serde_json::from_value(serde_json::json!({
            "type":"memory_turn_receipt", "reqId":"receipt", "clientRequestId":"receipt-while-rebuild",
            "threadId":"receipt-thread", "turnId":"turn"
        })).unwrap();
        let now = std::time::Instant::now();
        let receipt =
            tokio::time::timeout(std::time::Duration::from_millis(500), host.command(receipt))
                .await;
        eprintln!("receipt during rebuild: {:?}", now.elapsed());
        first.abort();
        let _ = first.await;
        let retry_host = host.clone();
        let mut retry = tokio::spawn(async move { retry_host.command(frame).await });
        let premature =
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut retry).await;
        let released = release_tx.send(());
        assert!(receipt.is_ok(), "receipt blocked by rebuild");
        receipt.unwrap().unwrap();
        assert!(
            premature.is_err(),
            "retry ran before the original rebuild completed"
        );
        assert!(released.is_ok(), "rebuild was cancelled with its caller");
        let reply = tokio::time::timeout(std::time::Duration::from_secs(10), retry)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(reply.deduped, Some(true));
        host.shutdown().await;
    }

    #[test]
    fn start_reservations_survive_cache_pressure_and_expire_only_after_settlement() {
        let mut cache = DedupeCache::with_capacity(2);
        let args = serde_json::json!({"type":"start_thread"});
        assert!(cache.reserve_start("one".into(), args.clone()));
        assert!(cache.reserve_start("two".into(), args.clone()));
        assert!(!cache.reserve_start("three".into(), args.clone()));
        for i in 0..10 {
            cache.insert(
                format!("other-{i}"),
                DedupeEntry {
                    args: Some(args.clone()),
                    rebuilt: None,
                    reply: Ok(CommandValue::default()),
                    rerun: false,
                },
            );
        }
        assert!(cache.get("one").is_some());
        assert!(cache.get("two").is_some());
        let entry = DedupeEntry {
            args: Some(args.clone()),
            rebuilt: None,
            reply: Ok(CommandValue::default()),
            rerun: false,
        };
        cache.insert("one".into(), entry);
        assert!(!cache.reserve_start("three".into(), args.clone()));
        cache.starts.get_mut("one").unwrap().0 =
            Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
        assert!(cache.get("one").is_none());
        assert!(cache.reserve_start("three".into(), args));
        assert!(cache.get("two").is_some());
    }

    #[tokio::test]
    async fn start_remote_lost_reply_remains_reconcilable() {
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let args = serde_json::json!({"type":"start_thread", "machine":{"nodeId":"peer"}});
        assert!(
            host.inner
                .dedupe
                .lock()
                .unwrap()
                .reserve_start("key".into(), args.clone())
        );
        let lost = Err(Refused::passing(
            Reason::UnknownOutcome,
            "remote reply lost",
        ));
        assert_eq!(
            remember(&host, "key".into(), args.clone(), lost, false, false)
                .unwrap_err()
                .reason,
            "unknown_outcome"
        );
        let entry = host.inner.dedupe.lock().unwrap().get("key").unwrap();
        assert!(entry.rerun);
        assert_eq!(entry.args.as_ref(), Some(&args));
        let success = Ok(CommandValue {
            thread_id: Some(ThreadId::new("remote-thread")),
            ..Default::default()
        });
        remember(&host, "key".into(), args, success, false, false).unwrap();
        let entry = host.inner.dedupe.lock().unwrap().get("key").unwrap();
        assert!(!entry.rerun);
        assert_eq!(
            entry.reply.unwrap().thread_id,
            Some(ThreadId::new("remote-thread"))
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn detached_start_survives_disconnected_caller_and_joins_retry() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        for worktree in [false, true] {
            let key = if worktree {
                "detached-worktree"
            } else {
                "detached-plain"
            };
            let mut json = serde_json::json!({"type":"start_thread", "reqId":"first", "clientRequestId":key,
                "kind":"user", "modelSelection":{"instanceId":"codex", "model":"test-model"}});
            if worktree {
                json["workspaceStrategy"] = serde_json::json!({"type":"worktree", "baseRef":"main", "startFromOrigin":false});
            }
            let frame: Command = serde_json::from_value(json.clone()).unwrap();
            let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = tokio::sync::oneshot::channel();
            START_TEST_PAUSE.lock().unwrap().insert(
                key.into(),
                MergeTestPause {
                    entered: entered_tx,
                    release: release_rx,
                },
            );
            let first_host = host.clone();
            let first_frame = frame.clone();
            let first = tokio::spawn(async move { first_host.command(first_frame).await });
            tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
                .await
                .unwrap()
                .unwrap();
            first.abort();
            let _ = first.await;
            json["title"] = serde_json::json!("different");
            let conflict: Command = serde_json::from_value(json).unwrap();
            assert_eq!(
                host.command(conflict).await.unwrap_err().reason,
                "idempotency_conflict"
            );
            let other: Command = serde_json::from_value(serde_json::json!({"type":"list_worktrees", "reqId":"other", "clientRequestId":key})).unwrap();
            assert_eq!(
                host.command(other).await.unwrap_err().reason,
                "idempotency_conflict"
            );
            let retry_host = host.clone();
            let retry_frame = frame.clone();
            let retry = tokio::spawn(async move { retry_host.command(retry_frame).await });
            release_tx.send(()).unwrap();
            let reply = tokio::time::timeout(std::time::Duration::from_secs(10), retry)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(reply.deduped, Some(true));
            let id = reply.thread_id.unwrap();
            let replay = host.command(frame).await.unwrap();
            assert_eq!(replay.thread_id.as_ref(), Some(&id));
            assert_eq!(replay.deduped, Some(true));
            assert_eq!(
                host.store().cards().iter().filter(|c| c.id == id).count(),
                1
            );
        }
        assert_eq!(host.store().cards().len(), 2);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn local_thread_guard_blocks_git_and_preserves_local_and_project_operations() {
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;

        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| {
            let output = goat2_host_testkit::git()
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            output.stdout
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.invalid"]);
        let file = repo.join("file.txt");
        std::fs::write(&file, b"original\n").unwrap();
        git(&["add", "file.txt"]);
        git(&["commit", "-qm", "initial"]);
        std::fs::write(&file, b"changed\n").unwrap();
        let before = git(&["rev-parse", "HEAD"]);

        let data = dir.path().join("data");
        let (store, _) = LaneAStore::open(&data).unwrap();
        let local = ThreadId::new("local-thread");
        let example: ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        let mut engine = example.engine;
        engine.cwd = repo.to_string_lossy().into_owned();
        store
            .create(
                &local,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: "local".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine,
                    follow_up_mode: FollowUpMode::Followup,
                    bot_work_kind: None,
                },
            )
            .unwrap();
        let host = Host::open(
            HostOptions::new(
                data.clone(),
                1,
                "token".into(),
                repo.to_string_lossy().into_owned(),
            ),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        host.set_machine_for_test(goat2_contracts::MachineRef {
            node_id: "local-node".into(),
            name: "Local".into(),
        });
        let save = |key: &str, thread: Option<&str>, machine: Option<&str>| {
            let mut frame = serde_json::json!({"type":"workspace_write_file", "reqId":"r",
                "clientRequestId":key, "cwd":repo.to_str().unwrap(), "relativePath":"file.txt", "contents":key});
            if let Some(thread) = thread {
                frame["threadId"] = thread.into();
            }
            if let Some(machine) = machine {
                frame["machine"] = serde_json::json!({"nodeId":machine, "name":"Other"});
            }
            serde_json::from_value::<Command>(frame).unwrap()
        };
        for frame in [
            save("foreign-write", Some("other-machine"), None),
            save("foreign-machine", Some(local.as_str()), Some("remote-node")),
        ] {
            let refusal = host.command(frame).await.unwrap_err();
            assert_eq!(refusal.reason, "thread_not_found");
            assert_eq!(std::fs::read(&file).unwrap(), b"changed\n");
        }
        host.command(save("local-write", Some(local.as_str()), None))
            .await
            .unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"local-write");
        let missing_thread = serde_json::json!({"type":"workspace_write_file", "reqId":"r",
            "clientRequestId":"project-write", "cwd":repo.to_str().unwrap(),
            "relativePath":"file.txt", "contents":"project-write"});
        assert!(serde_json::from_value::<Command>(missing_thread).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"local-write");
        std::fs::write(&file, b"changed\n").unwrap();
        let frame = |key: &str, thread: Option<&str>| {
            let mut value = serde_json::json!({
                "type":"git_run_action", "reqId":"r", "clientRequestId":key,
                "cwd":repo.to_str().unwrap(), "action":"commit", "commitMessage":"changed"
            });
            if let Some(thread) = thread {
                value["threadId"] = thread.into();
            } else {
                // DF1 e1e5e6d21f: a cwd-only Git write names its intent.
                value["cwdOnlyIntent"] = "project".into();
            }
            serde_json::from_value::<Command>(value).unwrap()
        };
        let refusal = host
            .command(frame("remote", Some("other-machine")))
            .await
            .unwrap_err();
        assert_eq!(refusal.reason, "thread_not_found");
        assert_eq!(std::fs::read(&file).unwrap(), b"changed\n");
        assert_eq!(git(&["rev-parse", "HEAD"]), before);
        let conflict = host
            .command(frame("remote", Some(local.as_str())))
            .await
            .unwrap_err();
        assert_eq!(conflict.reason, "idempotency_conflict");
        assert_eq!(git(&["rev-parse", "HEAD"]), before);
        host.command(frame("local", Some(local.as_str())))
            .await
            .unwrap();
        assert_ne!(git(&["rev-parse", "HEAD"]), before);

        std::fs::write(&file, b"project\n").unwrap();
        let local_head = git(&["rev-parse", "HEAD"]);
        host.command(frame("project", None)).await.unwrap();
        assert_ne!(git(&["rev-parse", "HEAD"]), local_head);
    }

    #[tokio::test]
    async fn omitted_start_stores_default_over_legacy_options_and_launch_args() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let start = |key: &str| {
            serde_json::from_value(serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":key,"kind":"user","modelSelection":{"instanceId":"codex","model":"m"}})).unwrap()
        };
        let options_id = host
            .command(start("options-start"))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        let launch_id = host
            .command(start("launch-start"))
            .await
            .unwrap()
            .thread_id
            .unwrap();
        let assert_mode = |id: &ThreadId, expected: bool, card_detector: bool| {
            let card = host.store().card(id).unwrap();
            assert_eq!(
                card.engine.interaction_mode,
                Some(goat2_contracts::ProviderInteractionMode::Default)
            );
            assert_eq!(super::super::is_plan_mode_card(&card), card_detector);
            assert_eq!(host.is_thread_in_plan_mode(id), expected);
            assert_eq!(
                host.serve_card(card).interaction_mode.unwrap().as_str(),
                if expected { "plan" } else { "default" }
            );
        };
        assert_mode(&options_id, false, false);
        let incoming = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"incoming-legacy-plan","kind":"user","modelSelection":{"instanceId":"codex","model":"m","options":[{"id":"mode","value":"plan"}]}});
        let incoming_id = host
            .command(serde_json::from_value(incoming).unwrap())
            .await
            .unwrap()
            .thread_id
            .unwrap();
        assert_mode(&incoming_id, false, false);
        let remove_incoming = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":"remove-incoming-plan","threadId":incoming_id,"modelSelection":{"instanceId":"codex","model":"m","options":[]}});
        host.command(serde_json::from_value(remove_incoming).unwrap())
            .await
            .unwrap();
        assert_mode(&incoming_id, false, false);
        for (key, opts, expected) in [
            (
                "add-plan",
                serde_json::json!([{"id":"mode","value":"plan"}]),
                false,
            ),
            ("remove-plan", serde_json::json!([]), false),
        ] {
            let cmd = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":key,"threadId":options_id,"modelSelection":{"instanceId":"codex","model":"m","options":opts}});
            host.command(serde_json::from_value(cmd).unwrap())
                .await
                .unwrap();
            assert_mode(&options_id, expected, expected);
        }
        for (value, expected) in [
            ("--permission-mode plan", false),
            ("--permission-mode default", false),
        ] {
            let instance = host.inner.providers.instance("codex").unwrap();
            let patch = goat2_contracts::ProviderConfigPatch(std::collections::BTreeMap::from([(
                "launchArgs".into(),
                Some(value.into()),
            )]));
            host.inner
                .providers
                .set_instance(&host, instance, &patch, &[])
                .unwrap();
            assert_mode(&launch_id, expected, false);
        }
    }

    #[tokio::test]
    async fn legacy_runtime_plan_log_replays_and_changes_back_to_default() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let thread_dir = dir.path().join("threads/legacy-runtime");
        std::fs::create_dir_all(&thread_dir).unwrap();
        std::fs::write(
            thread_dir.join("goat.jsonl"),
            include_str!("../../../goat2-host/tests/fixtures/legacy_plan_runtime.jsonl"),
        )
        .unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions {
                plan_mode_enabled: true,
                ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
            },
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let id = ThreadId::new("legacy-runtime");
        let card = host.store().card(&id).unwrap();
        assert!(super::super::is_plan_mode_card(&card));
        assert!(host.is_thread_in_plan_mode(&id));
        let mut supplied = card.clone();
        supplied.engine.interaction_mode = Some(goat2_contracts::ProviderInteractionMode::Default);
        assert_eq!(
            host.serve_card(supplied).interaction_mode.unwrap().as_str(),
            "default"
        );
        assert_eq!(
            host.serve_card(card).interaction_mode.unwrap().as_str(),
            "plan"
        );
        let change = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":"runtime-default","threadId":id,"runtimeMode":"full-access"});
        host.command(serde_json::from_value(change).unwrap())
            .await
            .unwrap();
        let card = host.store().card(&id).unwrap();
        assert!(card.engine.interaction_mode.is_none());
        assert!(!super::super::is_plan_mode_card(&card));
        assert!(!host.is_thread_in_plan_mode(&id));
        assert_eq!(
            host.serve_card(card).interaction_mode.unwrap().as_str(),
            "default"
        );
    }

    #[tokio::test]
    async fn plan_mode_off_by_default_refuses_plan_and_serves_saved_plan_threads_as_default() {
        // Owner 2026-12-05: Plan mode is off. The default host refuses Plan from any client, accepts an explicit
        // default (what current clients send) and omission, and a thread saved in Plan loads and runs as default.
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::sync::Arc;
        let plan_capable = || {
            let fake = FakeEngine::new(FakeScript::default());
            fake.set_supports_plan_mode(true);
            fake.set_probe(Ok(serde_json::from_value(serde_json::json!({"installed":true,"version":"1.0.0","status":"ready","auth":{"status":"authenticated","type":"chatgpt"},"models":[],"checkedAt":"2026-11-29T00:00:00Z"})).unwrap()));
            fake
        };
        let dir = tempfile::tempdir().unwrap();
        let saved = {
            let (store, _) = LaneAStore::open(dir.path()).unwrap();
            let mut opts =
                HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
            opts.plan_mode_enabled = true;
            let host = Host::open(
                opts,
                Arc::new(store),
                Arc::new(plan_capable()),
                StallRecorder::open(dir.path()).unwrap(),
            )
            .unwrap();
            host.start(&[]).await.unwrap();
            let start = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"saved-plan","kind":"user","interactionMode":"plan","modelSelection":{"instanceId":"codex","model":"m"}});
            let thread = host
                .command(serde_json::from_value(start).unwrap())
                .await
                .unwrap()
                .thread_id
                .unwrap();
            assert!(host.is_thread_in_plan_mode(&thread));
            host.shutdown().await;
            thread
        };
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        assert!(!opts.plan_mode_enabled);
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(plan_capable()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        assert_eq!(
            host.store().card(&saved).unwrap().engine.interaction_mode,
            Some(goat2_contracts::ProviderInteractionMode::Plan)
        );
        assert!(!host.is_thread_in_plan_mode(&saved));
        assert_eq!(
            host.serve_card(host.store().card(&saved).unwrap())
                .interaction_mode
                .unwrap()
                .as_str(),
            "default"
        );
        let start = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"start", "kind":"user", "modelSelection":{"instanceId":"codex","model":"m"}});
        let thread = host
            .command(serde_json::from_value(start.clone()).unwrap())
            .await
            .unwrap()
            .thread_id
            .unwrap();
        let mut explicit_default = start.clone();
        explicit_default["clientRequestId"] = serde_json::json!("start-default");
        explicit_default["interactionMode"] = serde_json::json!("default");
        let default_thread = host
            .command(serde_json::from_value(explicit_default).unwrap())
            .await
            .unwrap()
            .thread_id
            .unwrap();
        assert!(!host.is_thread_in_plan_mode(&default_thread));
        let mut plan = start.clone();
        plan["clientRequestId"] = serde_json::json!("start-plan");
        plan["interactionMode"] = serde_json::json!("plan");
        let refused = host
            .command(serde_json::from_value(plan).unwrap())
            .await
            .unwrap_err();
        assert_eq!(refused.reason, "not_allowed");
        assert_eq!(refused.message, "Plan mode is not enabled");
        for target in [&thread, &saved] {
            let change = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":format!("plan-{target}"),"threadId":target,"interactionMode":"plan"});
            let refused = host
                .command(serde_json::from_value(change).unwrap())
                .await
                .unwrap_err();
            assert_eq!(refused.reason, "not_allowed");
            let change = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":format!("default-{target}"),"threadId":target,"interactionMode":"default"});
            host.command(serde_json::from_value(change).unwrap())
                .await
                .unwrap();
            assert!(!host.is_thread_in_plan_mode(target));
        }
        host.shutdown().await;
    }

    #[tokio::test]
    async fn plan_probe_does_not_block_unrelated_start() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        opts.plan_mode_enabled = true;
        let fake = FakeEngine::new(FakeScript::default());
        fake.set_supports_plan_mode(true);
        fake.set_probe(Ok(serde_json::from_value(serde_json::json!({"installed":true,"version":"1.0.0","status":"ready","auth":{"status":"authenticated","type":"chatgpt"},"models":[],"checkedAt":"2026-11-29T00:00:00Z"})).unwrap()));
        let hold = fake.hold_probes();
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let plan_host = host.clone();
        let plan = tokio::spawn(async move {
            let request = serde_json::json!({"type":"start_thread", "reqId":"r", "clientRequestId":"held-plan", "kind":"user", "interactionMode":"plan", "modelSelection":{"instanceId":"codex","model":"m"}});
            plan_host
                .command(serde_json::from_value(request).unwrap())
                .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while fake.probes() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("probe started");
        let request = serde_json::json!({"type":"start_thread", "reqId":"r", "clientRequestId":"unrelated", "kind":"user", "modelSelection":{"instanceId":"codex","model":"m"}});
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            host.command(serde_json::from_value(request).unwrap()),
        )
        .await;
        hold.release();
        assert!(
            result
                .expect("unrelated command progresses while probe is held")
                .is_ok()
        );
        assert!(plan.await.unwrap().is_ok());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn remote_start_with_interaction_mode_requires_a_remote_connection() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        opts.plan_mode_enabled = true;
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        for mode in ["default", "plan"] {
            let request = serde_json::json!({"type":"start_thread", "reqId":"r", "clientRequestId":format!("remote-{mode}"), "kind":"user", "machine":{"nodeId":"remote","name":"Remote"}, "interactionMode":mode, "modelSelection":{"instanceId":"codex","model":"m", "options":[{"id":"mode","value":"plan"}]}});
            let err = host
                .command(serde_json::from_value(request).unwrap())
                .await
                .unwrap_err();
            assert_eq!(err.reason, "not_available", "{mode}: {err:?}");
            assert!(
                err.message.contains("not connected right now"),
                "{mode}: {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn interaction_mode_enabled_changes_durable_and_served_state() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        opts.plan_mode_enabled = true;
        let fake = FakeEngine::new(FakeScript::default());
        fake.set_supports_plan_mode(true);
        let fake_control = fake.clone();
        fake.set_probe(Ok(serde_json::from_value(serde_json::json!({"installed":true,"version":"1.0.0","status":"ready","auth":{"status":"authenticated","type":"chatgpt"},"models":[],"checkedAt":"2026-11-29T00:00:00Z"})).unwrap()));
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(fake),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        assert_eq!(fake_control.probes(), 0);
        let start = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"start-plan","kind":"user","interactionMode":"plan","modelSelection":{"instanceId":"codex","model":"m"}});
        let thread = host
            .command(serde_json::from_value(start).unwrap())
            .await
            .unwrap()
            .thread_id
            .unwrap();
        let mut child = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"child","kind":"worker","parent":thread,"modelSelection":{"instanceId":"codex","model":"m","options":[{"id":"mode","value":"default"}]}});
        let child_id = host
            .command(serde_json::from_value(child.clone()).unwrap())
            .await
            .unwrap()
            .thread_id
            .unwrap();
        assert!(host.is_thread_in_plan_mode(&child_id));
        child["clientRequestId"] = serde_json::json!("child-explicit-default");
        child["interactionMode"] = serde_json::json!("default");
        assert!(
            host.command(serde_json::from_value(child).unwrap())
                .await
                .is_err()
        );
        let side = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"side","kind":"user","sideChatOf":thread,"modelSelection":{"instanceId":"codex","model":"other"}});
        let side_id = host
            .command(serde_json::from_value(side).unwrap())
            .await
            .unwrap()
            .thread_id
            .unwrap();
        assert!(!host.is_thread_in_plan_mode(&side_id));
        let mut mode_wakeups = host.subscribe_secret_events();
        for mode in ["plan", "default", "plan"] {
            if mode != "plan"
                || host.store().card(&thread).unwrap().engine.interaction_mode
                    != Some(goat2_contracts::ProviderInteractionMode::Plan)
            {
                let change = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":format!("change-{mode}"),"threadId":thread,"interactionMode":mode});
                host.command(serde_json::from_value(change).unwrap())
                    .await
                    .unwrap();
                assert_eq!(mode_wakeups.try_recv().unwrap(), Some(thread.clone()));
            }
            let card = host.store().card(&thread).unwrap();
            assert_eq!(
                card.engine.interaction_mode.as_ref().unwrap().as_str(),
                mode
            );
            assert_eq!(
                host.serve_card(card)
                    .interaction_mode
                    .as_ref()
                    .unwrap()
                    .as_str(),
                mode
            );
            assert_eq!(host.is_thread_in_plan_mode(&thread), mode == "plan");
        }
        let default_parent = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"default-parent","kind":"user","interactionMode":"default","modelSelection":{"instanceId":"codex","model":"m","options":[{"id":"mode","value":"plan"}]}});
        let default_parent = host
            .command(serde_json::from_value(default_parent).unwrap())
            .await
            .unwrap()
            .thread_id
            .unwrap();
        assert!(!host.is_thread_in_plan_mode(&default_parent));
        let legacy_child = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"legacy-plan-child","kind":"worker","parent":default_parent,"modelSelection":{"instanceId":"codex","model":"m","options":[{"id":"mode","value":"plan"}]}});
        let legacy_child = host
            .command(serde_json::from_value(legacy_child).unwrap())
            .await
            .unwrap()
            .thread_id
            .unwrap();
        assert!(!host.is_thread_in_plan_mode(&legacy_child));
        fake_control.set_supports_plan_mode(false);
        let default = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":"change-unsupported-default","threadId":thread,"interactionMode":"default"});
        host.command(serde_json::from_value(default).unwrap())
            .await
            .unwrap();
        let plan = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":"change-unsupported-plan","threadId":thread,"interactionMode":"plan"});
        assert!(
            host.command(serde_json::from_value(plan).unwrap())
                .await
                .is_err()
        );
        assert!(!host.is_thread_in_plan_mode(&thread));
    }

    #[tokio::test]
    async fn interaction_mode_pi_legacy_options_default_but_explicit_plan_is_refused() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::EngineFactory;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        opts.plan_mode_enabled = true;
        let factories = std::collections::BTreeMap::from([(
            "pi".to_owned(),
            Arc::new(FakeEngine::new(FakeScript::default())) as Arc<dyn EngineFactory>,
        )]);
        let host = Host::open_with_factories(
            opts,
            Arc::new(store),
            factories,
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let mut request = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"pi-legacy","kind":"user","modelSelection":{"instanceId":"pi","model":"m","options":[{"id":"mode","value":"plan"}]}});
        let thread = host
            .command(serde_json::from_value(request.clone()).unwrap())
            .await
            .unwrap()
            .thread_id
            .unwrap();
        assert!(!host.is_thread_in_plan_mode(&thread));
        request["clientRequestId"] = serde_json::json!("pi-explicit");
        request["interactionMode"] = serde_json::json!("plan");
        assert!(
            host.command(serde_json::from_value(request).unwrap())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn inventory_read_reserves_without_caching_a_reply() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let frame: Command = serde_json::from_value(serde_json::json!({
            "type":"list_worktrees", "reqId":"r", "clientRequestId":"inventory-key"
        }))
        .unwrap();
        // P5-W: the read answers now (no project: an empty inventory); its key is still only
        // reserved, never a cached reply.
        let answer = host.command(frame).await.unwrap();
        assert!(
            answer
                .worktree_inventory
                .is_some_and(|i| i.worktrees.is_empty())
        );
        let entry = host
            .inner
            .dedupe
            .lock()
            .unwrap()
            .get("inventory-key")
            .unwrap();
        assert!(entry.rerun);
        assert!(
            entry.reply.is_ok(),
            "reads must not retain the refusal as a cached reply"
        );
    }

    #[tokio::test]
    async fn computer_use_apps_read_reserves_key_without_caching_the_refusal() {
        use crate::api::WsHost;
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let frame: Command = serde_json::from_value(serde_json::json!({
            "type":"list_computer_use_apps", "reqId":"r", "clientRequestId":"apps-key", "threadId":"t"
        })).unwrap();
        for _ in 0..2 {
            assert_eq!(
                host.command(frame.clone()).await.unwrap_err().reason,
                "not_available"
            );
            let entry = host.inner.dedupe.lock().unwrap().get("apps-key").unwrap();
            assert!(entry.rerun);
            assert!(entry.reply.is_ok(), "a read must not cache its refusal");
        }
    }

    /// C5-36 review P1: a start recovered from the log after a restart matches a resend only when
    /// its attachments are the same too.
    #[test]
    fn a_recovered_start_matches_only_the_same_attachments() {
        let file = |id: &str| -> goat2_contracts::ChatAttachment {
            serde_json::from_value(serde_json::json!({"type":"file","id":id,"name":"n.txt",
                "mimeType":"text/plain","sizeBytes":3}))
            .unwrap()
        };
        let entry = |files: Vec<goat2_contracts::ChatAttachment>| DedupeEntry {
            args: None,
            rebuilt: Some(RebuiltInput {
                thread_id: "t".into(),
                text: "hi".into(),
                attachments: files,
                context_records: Vec::new(),
                first_input: true,
                project_id: None,
                model_override: None,
            }),
            reply: Ok(CommandValue::default()),
            rerun: false,
        };
        let start = |files: Option<Vec<goat2_contracts::ChatAttachment>>| -> Command {
            let mut v = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"k",
                "kind":"user","text":"hi"});
            if let Some(files) = files {
                v["attachments"] = serde_json::to_value(files).unwrap();
            }
            serde_json::from_value(v).unwrap()
        };
        let args = serde_json::Value::Null;
        assert!(entry(vec![]).matches(&start(None), &args));
        assert!(entry(vec![]).matches(&start(Some(vec![])), &args));
        assert!(!entry(vec![]).matches(&start(Some(vec![file("a")])), &args));
        assert!(entry(vec![file("a")]).matches(&start(Some(vec![file("a")])), &args));
        assert!(!entry(vec![file("a")]).matches(&start(Some(vec![file("b")])), &args));
        assert!(!entry(vec![file("a")]).matches(&start(None), &args));
    }

    /// Debug async frames on the command path hold CommandValue by value about 180 times
    /// (handle_merge_back_inner alone ~48 slots), so its size sets how deep merge_test and the
    /// merge_back_* tests can go on the default 2 MiB test-thread stack (18ff42c6090 at 11,744 B
    /// and the remote start at 11,488 B both overflowed). Box new large struct payloads instead of
    /// raising this bound or the test stack.
    #[test]
    fn command_value_stays_small_enough_for_the_debug_command_stack() {
        let size = std::mem::size_of::<CommandValue>();
        println!("CommandValue: {size} bytes");
        assert!(
            size <= 8_192,
            "CommandValue grew to {size} bytes; box the new large Option<struct> field"
        );
    }

    #[tokio::test]
    async fn simultaneous_merge_requests_join_or_conflict() {
        Box::pin(merge_test("join")).await;
    }

    #[tokio::test]
    async fn merge_caller_cancellation_preserves_acceptance() {
        Box::pin(merge_test("cancel")).await;
    }

    #[tokio::test]
    async fn merge_settlement_failure_remains_unknown() {
        Box::pin(merge_test("settlement")).await;
    }

    #[tokio::test]
    async fn merge_shutdown_aborts_paused_preparation() {
        Box::pin(merge_test("shutdown")).await;
    }

    #[tokio::test]
    async fn merge_back_shutdown_bounded_admitting_reconciles_after_restart() {
        Box::pin(merge_test("bounded")).await;
    }

    #[tokio::test]
    async fn merge_back_caller_ends_after_admission_releases_receipt() {
        Box::pin(merge_test("fence-ended")).await;
    }

    #[tokio::test]
    async fn merge_back_stopping_caller_releases_receipt() {
        Box::pin(merge_test("fence-stopping")).await;
    }

    #[tokio::test]
    async fn merge_back_replaced_caller_releases_receipt() {
        Box::pin(merge_test("fence-replaced")).await;
    }

    #[tokio::test]
    async fn merge_back_concurrent_caller_ending_releases_receipt() {
        Box::pin(merge_test("fence-concurrent")).await;
    }

    #[tokio::test]
    async fn merge_back_ended_caller_receipt_absent_after_restart() {
        Box::pin(merge_test("fence-restart")).await;
    }

    #[tokio::test]
    async fn merge_back_self_caller_ends_before_actor_step() {
        Box::pin(merge_test("fence-self")).await;
    }

    #[tokio::test]
    async fn merge_back_late_turn_started_keeps_stop_fence() {
        Box::pin(merge_test("fence-late-start")).await;
    }

    /// Bounds a wait in [merge_test] so a regression (the merge failing before it reaches the
    /// test pause, or a Stop reply that never comes) fails the test instead of hanging it.
    async fn merge_wait<T>(what: &str, wait: impl std::future::Future<Output = T>) -> T {
        tokio::time::timeout(std::time::Duration::from_secs(60), wait)
            .await
            .unwrap_or_else(|_| panic!("merge_test: {what} did not happen within 60 s"))
    }

    async fn merge_test(case: &str) {
        use crate::api::{McpHost, SurfaceResult, WsHost};
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::{LaneAStore, ThreadStore};
        use goat2_contracts::{
            FollowUpMode, ForkedFrom, InputKind, LogEvent, RunFinished, RunOutcome, RunStarted,
            ThreadCreated, ThreadKind,
        };
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let store = Arc::new(store);
        let example: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        let target = ThreadId::new("concurrent-merge-target");
        let source = ThreadId::new("concurrent-merge-source");
        let caller_id = if case == "fence-self" {
            target.clone()
        } else {
            ThreadId::new("concurrent-merge-caller")
        };
        let created = |forked_from| ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: "merge".into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from,
            engine_ref: None,
            workspace: None,
            client_request_id: None,
            request_hash: None,
            engine: example.engine.clone(),
            follow_up_mode: FollowUpMode::Followup,
            bot_work_kind: None,
        };
        if case.starts_with("fence-") && case != "fence-self" {
            store.create(&caller_id, created(None)).unwrap();
        }
        let parent = (case == "fence-late-start").then(|| goat2_contracts::ParentRef {
            thread_id: caller_id.clone(),
            by_item_id: "item".into(),
        });
        let mut target_created = created(None);
        target_created.parent = parent.clone();
        store.create(&target, target_created).unwrap();
        let card = store.card(&target).unwrap();
        let mut source_created = created(Some(ForkedFrom {
            thread_id: target.clone(),
            epoch: Some(card.epoch),
            seq: card.applied_seq,
            run_id: None,
        }));
        source_created.parent = parent;
        store.create(&source, source_created).unwrap();
        store
            .append(
                &source,
                vec![
                    LogEvent::RunStarted(RunStarted {
                        run_id: "finished".into(),
                        input_ids: vec![],
                        generation: 1,
                        engine_ref: None,
                    }),
                    LogEvent::RunFinished(RunFinished {
                        run_id: "finished".into(),
                        outcome: RunOutcome::Completed,
                        stopped_by: None,
                        reason: None,
                        token_usage: None,
                        model_unavailable: None,
                    }),
                ],
            )
            .unwrap();
        let fake = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            store.clone(),
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let key = format!("merge-test-{case}");
        let frame = |run: Option<&str>| -> Command {
            let mut value = serde_json::json!({
                "type": "merge_back", "reqId": "r", "clientRequestId": &key,
                "threadId": source, "targetThreadId": target,
            });
            if let Some(run) = run {
                value["runId"] = run.into();
            }
            serde_json::from_value(value).unwrap()
        };
        if case == "fence-late-start" {
            return Box::pin(async {
                fake.hold_turn_started(&caller_id, true);
            fake.hold_interrupts(true);
            let start = serde_json::from_value(serde_json::json!({
                "type":"send_input", "reqId":"r", "clientRequestId":"late-start-input",
                "threadId":caller_id, "text":"work", "mode":"followup"
            }))
            .unwrap();
            host.command(start).await.unwrap();
            let grant = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    let token = fake.calls().into_iter().find_map(|call| match call {
                        FakeCall::Start {
                            thread_id,
                            mcp_token,
                            ..
                        } if thread_id == caller_id => Some(mcp_token),
                        _ => None,
                    });
                    if fake.active_turn(&caller_id).is_some()
                        && matches!(
                            host.start_gate_probe(&caller_id),
                            Some((crate::core::GateState::Waiting, _))
                        )
                        && let Some(grant) = token.as_deref().and_then(|token| host.grant(token))
                    {
                        break grant;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("turn and waiting gate");
            let (tx, rx) = tokio::sync::oneshot::channel();
            assert!(host.send(
                &caller_id,
                Msg::Stop {
                    hold: true,
                    reply: Some(tx)
                }
            ));
            tokio::time::timeout(std::time::Duration::from_secs(10), rx)
                .await
                .expect("Stop reply")
                .unwrap()
                .unwrap();
            assert!(host.runtime_of(&caller_id).unwrap().stopping);
            fake.hold_turn_started(&caller_id, false);
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                while !matches!(
                    host.start_gate_probe(&caller_id),
                    Some((crate::core::GateState::Bound, _))
                ) {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("late TurnStarted bound");
            assert!(host.runtime_of(&caller_id).unwrap().stopping);
            let caller = host.caller(&grant).await.unwrap();
            let args = crate::api::ThreadMergeBackArgs {
                source_thread_id: Some(source.clone()),
                target_thread_id: target.clone(),
                source_point: crate::api::MergeBackSourcePoint::Run {
                    run_id: "finished".into(),
                },
                client_request_id: key.clone(),
            };
            host.authorize_thread_merge_back(&caller, &args)
                .await
                .unwrap();
            match tokio::time::timeout(
                std::time::Duration::from_secs(10),
                host.thread_merge_back(&caller, args),
            )
            .await
            .expect("merge reply")
            {
                SurfaceResult::Error { error } => assert_eq!(error.reason, "no_active_run"),
                other => panic!("stopping caller must be refused: {other:?}"),
            }
            assert_eq!(store.read_after(&target, 0).unwrap().iter().filter(|line| matches!(
                &line.event, LogEvent::InputAccepted(input) if input.kind == Some(InputKind::MergeBack)
            )).count(), 0);
            let count: i64 = host
                .keys()
                .durable()
                .unwrap()
                .with_db(|db| {
                    db.query_row("SELECT count(*) FROM merge_back_receipts", [], |row| {
                        row.get(0)
                    })
                })
                .unwrap();
            assert_eq!(count, 0, "no admitting or rejected receipt remains");
            assert_eq!(fake.release_interrupts(&caller_id), 1);
            host.shutdown().await;
            })
            .await;
        }
        if case.starts_with("fence-") {
            return Box::pin(async {
            async fn active(host: &Host, id: &ThreadId) -> CallerRun {
                tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    loop {
                        if let Some(rt) = host.runtime_of(id)
                            && let Some(run_id) = rt.active_run
                        {
                            return CallerRun {
                                thread_id: id.clone(),
                                run_id,
                                process_generation: rt.process_generation,
                            };
                        }
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("caller run did not start")
            }
            let send = |key: &str| {
                serde_json::from_value(serde_json::json!({
                    "type":"send_input", "reqId":"r", "clientRequestId":key,
                    "threadId":caller_id, "text":"work", "mode":"followup"
                }))
                .unwrap()
            };
            host.command(send("fence-start")).await.unwrap();
            let caller = active(&host, &caller_id).await;
            let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = tokio::sync::oneshot::channel();
            MERGE_TEST_ADMIT_PAUSE.lock().unwrap().insert(
                key.clone(),
                MergeTestPause {
                    entered: entered_tx,
                    release: release_rx,
                },
            );
            let first_host = host.clone();
            let first_caller = caller.clone();
            let first_frame = frame(Some("finished"));
            let first = tokio::spawn(async move {
                handle_merge_back_for(&first_host, first_frame, Some(first_caller)).await
            });
            merge_wait("the merge-back reaching the admit pause", entered_rx)
                .await
                .unwrap();
            let mut concurrent = if case == "fence-concurrent" {
                Some(Box::pin(handle_merge_back_for(
                    &host,
                    frame(Some("finished")),
                    Some(caller.clone()),
                )))
            } else {
                None
            };
            if let Some(second) = concurrent.as_mut() {
                assert!(futures_util::poll!(second.as_mut()).is_pending());
            }
            if case == "fence-stopping" {
                fake.hold_interrupts(true);
                let (tx, rx) = tokio::sync::oneshot::channel();
                assert!(host.send(
                    &caller_id,
                    Msg::Stop {
                        hold: true,
                        reply: Some(tx)
                    }
                ));
                merge_wait("the Stop reply", rx).await.unwrap().unwrap();
                assert!(host.runtime_of(&caller_id).unwrap().stopping);
            } else {
                assert!(fake.finish_turn(&caller_id, "done"));
                tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    while host.runtime_of(&caller_id).unwrap().active_run.is_some() {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("caller run did not end");
            }
            if case == "fence-replaced" {
                host.command(send("fence-replacement")).await.unwrap();
                assert_ne!(active(&host, &caller_id).await.run_id, caller.run_id);
            }
            release_tx.send(()).unwrap();
            assert_eq!(first.await.unwrap().unwrap_err().reason, "no_active_run");
            if let Some(second) = concurrent {
                assert_eq!(second.await.unwrap_err().reason, "no_active_run");
            }
            let count_receipts = || {
                host.keys()
                    .durable()
                    .unwrap()
                    .with_db(|db| {
                        db.query_row(
                            "SELECT count(*) FROM merge_back_receipts WHERE key = ?1",
                            [crate::mcp::key_domains::merge_back::key(&key)],
                            |row| row.get::<_, i64>(0),
                        )
                    })
                    .unwrap()
            };
            assert_eq!(count_receipts(), 0);
            assert_eq!(store.read_after(&target, 0).unwrap().iter().filter(|line| matches!(
                &line.event, LogEvent::InputAccepted(input) if input.kind == Some(InputKind::MergeBack)
            )).count(), 0);
            if case == "fence-restart" {
                host.shutdown().await;
                let reopened = Host::open(
                    HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
                    store.clone(),
                    Arc::new(FakeEngine::new(FakeScript::default())),
                    StallRecorder::open(dir.path()).unwrap(),
                )
                .unwrap();
                reopened.start(&[]).await.unwrap();
                let count: i64 = reopened
                    .keys()
                    .durable()
                    .unwrap()
                    .with_db(|db| {
                        db.query_row(
                            "SELECT count(*) FROM merge_back_receipts WHERE key = ?1",
                            [crate::mcp::key_domains::merge_back::key(&key)],
                            |row| row.get(0),
                        )
                    })
                    .unwrap();
                assert_eq!(count, 0);
                reopened.shutdown().await;
                return;
            }
            if case == "fence-stopping" {
                assert_eq!(fake.release_interrupts(&caller_id), 1);
                tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    while host.runtime_of(&caller_id).unwrap().active_run.is_some() {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .unwrap();
            }
            if case != "fence-replaced" {
                host.command(send("fence-retry-start")).await.unwrap();
            }
            let next = active(&host, &caller_id).await;
            assert_ne!(next.run_id, caller.run_id);
            let accepted =
                handle_merge_back_for(&host, frame(Some("finished")), Some(next.clone()))
                    .await
                    .unwrap();
            let replay = handle_merge_back_for(&host, frame(Some("finished")), Some(next))
                .await
                .unwrap();
            assert_eq!(accepted.input_id, replay.input_id);
            assert_eq!(store.read_after(&target, 0).unwrap().iter().filter(|line| matches!(
                &line.event, LogEvent::InputAccepted(input) if input.kind == Some(InputKind::MergeBack)
            )).count(), 1);
            host.shutdown().await;
            })
            .await;
        }
        if case == "settlement" {
            MERGE_TEST_FAIL_SETTLEMENT
                .lock()
                .unwrap()
                .insert(key.clone());
            assert_eq!(
                host.command(frame(Some("finished")))
                    .await
                    .unwrap_err()
                    .reason,
                "unknown_outcome"
            );
            let keys = host.keys();
            let durable = keys.durable().unwrap();
            let state: String = durable
                .with_db(|db| {
                    db.query_row(
                        "SELECT state FROM merge_back_receipts WHERE key = ?1",
                        [crate::mcp::key_domains::merge_back::key(&key)],
                        |row| row.get(0),
                    )
                })
                .unwrap();
            assert_eq!(state, "admitting");
            assert_eq!(
                host.command(frame(Some("finished")))
                    .await
                    .unwrap_err()
                    .reason,
                "unknown_outcome"
            );
            assert_eq!(
                host.command(frame(None)).await.unwrap_err().reason,
                "idempotency_conflict"
            );
        } else {
            let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = tokio::sync::oneshot::channel();
            let pauses = if case == "bounded" {
                &MERGE_TEST_ADMIT_PAUSE
            } else {
                &MERGE_TEST_PAUSE
            };
            pauses.lock().unwrap().insert(
                key.clone(),
                MergeTestPause {
                    entered: entered_tx,
                    release: release_rx,
                },
            );
            let first_host = host.clone();
            let first_frame = frame(Some("finished"));
            let first = tokio::spawn(async move { first_host.command(first_frame).await });
            merge_wait("the merge-back reaching the test pause", entered_rx)
                .await
                .unwrap();
            if case == "bounded" {
                // An admitted start that never settles consumes the engine shutdown budget.
                host.admit_start().unwrap();
                tokio::time::pause();
                let phase_start = tokio::time::Instant::now();
                let shutting_host = host.clone();
                let mut shutdown = tokio::spawn(async move { shutting_host.shutdown().await });
                tokio::task::yield_now().await;
                assert!(!shutdown.is_finished());
                tokio::time::advance(std::time::Duration::from_secs(2)).await;
                let _ = tokio::time::timeout(std::time::Duration::from_millis(10), first)
                    .await
                    .expect("merge was not aborted at the shutdown bound")
                    .unwrap();
                tokio::time::advance(
                    crate::core::ENGINE_SHUTDOWN_BUDGET.saturating_sub(phase_start.elapsed()),
                )
                .await;
                // Tokio timers expire on the next millisecond tick.
                tokio::time::advance(std::time::Duration::from_millis(1)).await;
                for _ in 0..100 {
                    if host.inner.starting.lock().unwrap().is_empty() {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
                assert!(
                    host.inner.starting.lock().unwrap().is_empty(),
                    "engine phase exceeded its shared deadline: {:?}",
                    phase_start.elapsed()
                );
                assert!(
                    phase_start.elapsed()
                        <= crate::core::ENGINE_SHUTDOWN_BUDGET
                            + std::time::Duration::from_millis(1)
                );
                (&mut shutdown).await.unwrap();
                drop(release_tx);
                let reopened = Host::open(
                    HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
                    store.clone(),
                    Arc::new(FakeEngine::new(FakeScript::default())),
                    StallRecorder::open(dir.path()).unwrap(),
                )
                .unwrap();
                reopened.start(&[]).await.unwrap();
                let retry = reopened.command(frame(Some("finished"))).await.unwrap();
                let replay = reopened.command(frame(Some("finished"))).await.unwrap();
                assert_eq!(retry.input_id, replay.input_id);
                assert_eq!(replay.deduped, Some(true));
                assert_eq!(store.read_after(&target, 0).unwrap().iter().filter(|line| matches!(
                    &line.event, LogEvent::InputAccepted(input) if input.kind == Some(InputKind::MergeBack)
                )).count(), 1);
                reopened.shutdown().await;
                return;
            } else if case == "shutdown" {
                host.shutdown().await;
                let _ = release_tx.send(());
                let _ = first.await;
                assert_eq!(store.read_after(&target, 0).unwrap().iter().filter(|line| matches!(
                    &line.event, LogEvent::InputAccepted(input) if input.kind == Some(InputKind::MergeBack)
                )).count(), 0);
                let keys = host.keys();
                let count: i64 = keys
                    .durable()
                    .unwrap()
                    .with_db(|db| {
                        db.query_row(
                            "SELECT count(*) FROM merge_back_receipts WHERE key = ?1",
                            [crate::mcp::key_domains::merge_back::key(&key)],
                            |row| row.get(0),
                        )
                    })
                    .unwrap();
                assert_eq!(count, 0);
                return;
            } else if case == "cancel" {
                first.abort();
                assert!(first.await.unwrap_err().is_cancelled());
                release_tx.send(()).unwrap();
                let retry = host.command(frame(Some("finished"))).await.unwrap();
                let replay = host.command(frame(Some("finished"))).await.unwrap();
                assert_eq!(retry.input_id, replay.input_id);
                assert!(retry.input_id.is_some());
                assert_eq!(replay.deduped, Some(true));
                let accepted = store
                    .read_after(&target, 0)
                    .unwrap()
                    .into_iter()
                    .find_map(|line| {
                        if let LogEvent::InputAccepted(input) = line.event
                            && input.kind == Some(InputKind::MergeBack)
                        {
                            Some(input.input_id)
                        } else {
                            None
                        }
                    })
                    .unwrap();
                assert_eq!(retry.input_id, Some(accepted));
                let keys = host.keys();
                let state: String = keys
                    .durable()
                    .unwrap()
                    .with_db(|db| {
                        db.query_row(
                            "SELECT state FROM merge_back_receipts WHERE key = ?1",
                            [crate::mcp::key_domains::merge_back::key(&key)],
                            |row| row.get(0),
                        )
                    })
                    .unwrap();
                assert_eq!(state, "accepted");
            } else {
                let retry = host.command(frame(Some("finished")));
                tokio::pin!(retry);
                assert!(futures_util::poll!(retry.as_mut()).is_pending());
                assert_eq!(
                    host.command(frame(None)).await.unwrap_err().reason,
                    "idempotency_conflict"
                );
                release_tx.send(()).unwrap();
                let first = first.await.unwrap().unwrap();
                let retry = retry.await.unwrap();
                assert_eq!(first.input_id, retry.input_id);
                assert_eq!(retry.deduped, Some(true));
            }
        }
        assert_eq!(store.read_after(&target, 0).unwrap().iter().filter(|line| matches!(
            &line.event, LogEvent::InputAccepted(input) if input.kind == Some(InputKind::MergeBack)
        )).count(), 1);
        host.shutdown().await;
    }

    /// Lane C review on be147f7: a save's cached reply holds no path; a replay rebuilds it from the
    /// retry's arguments.
    #[test]
    fn a_cached_save_reply_keeps_no_path_and_a_replay_rebuilds_it() {
        let reply: CommandReply = Ok(CommandValue {
            workspace_file_written: Some(goat2_contracts::workspace_files::WorkspaceFileWritten {
                relative_path: "notes/PATH-SENTINEL.md".into(),
                version: Some("sha256:x".into()),
            }),
            ..Default::default()
        });
        let cached = without_saved_path(&reply);
        assert!(!format!("{cached:?}").contains("PATH-SENTINEL"));
        let retry: Command =
            serde_json::from_value(serde_json::json!({"type":"workspace_write_file",
            "reqId":"r","clientRequestId":"k","cwd":"/w","threadId":"t","relativePath":"notes/./PATH-SENTINEL.md",
            "contents":"x"}))
            .unwrap();
        let replayed = with_saved_path(cached, &retry).unwrap();
        assert_eq!(
            replayed.workspace_file_written.unwrap().relative_path,
            "notes/PATH-SENTINEL.md"
        );
    }

    /// Lane C review on 887b576: a file save's dedupe entry keeps a digest, never the contents.
    #[test]
    fn a_file_save_is_kept_only_as_a_keyed_digest() {
        let save = |contents: &str| -> Command {
            serde_json::from_value(
                serde_json::json!({"type":"workspace_write_file","reqId":"r",
                "clientRequestId":"k","cwd":"/w","threadId":"t","relativePath":"a.txt","contents":contents}),
            )
            .unwrap()
        };
        let kept = dedupe_args(&save("CONTENTS-SENTINEL-1"));
        assert!(kept.is_string(), "{kept}");
        assert!(!kept.to_string().contains("CONTENTS-SENTINEL-1"));
        assert_eq!(kept, dedupe_args(&save("CONTENTS-SENTINEL-1")));
        assert_ne!(kept, dedupe_args(&save("CONTENTS-SENTINEL-2")));
    }

    fn respond(secret: &str) -> Command {
        Command::ProviderAuthRespond {
            machine: None,
            req_id: "r".into(),
            client_request_id: "k".into(),
            instance_id: "codex".into(),
            flow_id: "flow-1".into(),
            interaction_id: "creds-1".into(),
            response: goat2_contracts::ProviderAuthResponse::Credentials {
                values: [("apiKey".to_owned(), secret.to_owned())].into(),
            },
        }
    }

    #[test]
    fn a_sign_in_answer_is_kept_only_as_a_keyed_digest() {
        let kept = dedupe_args(&respond("sk-SECRET-1"));
        let Value::String(digest) = &kept else {
            panic!("not a digest: {kept}");
        };
        assert_eq!(digest.len(), 64);
        assert!(digest.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(!kept.to_string().contains("sk-SECRET-1"));
        // A retry matches; another answer does not.
        assert_eq!(kept, dedupe_args(&respond("sk-SECRET-1")));
        assert_ne!(kept, dedupe_args(&respond("sk-SECRET-2")));
        // Not a bare hash of the arguments: the per-process key is mixed in.
        use sha2::Digest;
        let bare =
            sha2::Sha256::digest(serde_json::to_vec(&args_of(&respond("sk-SECRET-1"))).unwrap());
        let bare: String = bare.iter().map(|b| format!("{b:02x}")).collect();
        assert_ne!(digest, &bare);
    }

    #[test]
    fn environment_values_are_kept_only_as_a_keyed_digest() {
        let frame = |value: Option<&str>| Command::SetProviderInstance {
            req_id: "r".into(),
            client_request_id: "k".into(),
            instance_id: "codex-2".into(),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: None,
            config: Default::default(),
            environment: vec![goat2_contracts::ProviderEnvironmentPatch {
                name: "MY_TOKEN".into(),
                value: value.map(str::to_owned),
                sensitive: None,
            }],
            machine: None,
        };
        let kept = dedupe_args(&frame(Some("tok-SECRET-1")));
        assert!(kept.is_string(), "a digest: {kept}");
        assert!(!kept.to_string().contains("tok-SECRET-1"));
        assert_ne!(kept, dedupe_args(&frame(Some("tok-SECRET-2"))));
        // A removal carries no value: kept as is.
        assert!(dedupe_args(&frame(None)).is_object());
    }

    #[test]
    fn antigravity_config_api_key_is_kept_only_as_a_keyed_digest() {
        let frame = |api_key: Option<&str>| Command::SetProviderInstance {
            req_id: "r".into(),
            client_request_id: "k".into(),
            instance_id: "antigravity".into(),
            driver: "antigravity".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: None,
            config: goat2_contracts::ProviderConfigPatch(
                [(
                    crate::providers::settings::API_KEY.to_owned(),
                    api_key.map(str::to_owned),
                )]
                .into(),
            ),
            environment: Vec::new(),
            machine: None,
        };
        let kept = dedupe_args(&frame(Some("AIza-SECRET-1")));
        assert!(kept.is_string(), "expected keyed digest, got {kept}");
        assert!(!kept.to_string().contains("AIza-SECRET-1"));
        assert_ne!(kept, dedupe_args(&frame(Some("AIza-SECRET-2"))));
        // Clearing apiKey carries no secret value: kept as object.
        assert!(dedupe_args(&frame(None)).is_object());
    }

    #[test]
    fn opencode_config_server_password_is_kept_only_as_a_keyed_digest() {
        let frame = |password: Option<&str>| Command::SetProviderInstance {
            req_id: "r".into(),
            client_request_id: "k".into(),
            instance_id: "opencode".into(),
            driver: "opencode".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: None,
            config: goat2_contracts::ProviderConfigPatch(
                [
                    (
                        crate::providers::settings::SERVER_URL.to_owned(),
                        Some("http://127.0.0.1:4096".to_owned()),
                    ),
                    (
                        crate::providers::settings::SERVER_PASSWORD.to_owned(),
                        password.map(str::to_owned),
                    ),
                ]
                .into(),
            ),
            environment: Vec::new(),
            machine: None,
        };
        let kept = dedupe_args(&frame(Some("opencode-pw-SECRET-1")));
        assert!(kept.is_string(), "expected keyed digest, got {kept}");
        assert!(!kept.to_string().contains("opencode-pw-SECRET-1"));
        assert_ne!(kept, dedupe_args(&frame(Some("opencode-pw-SECRET-2"))));
        // Clearing serverPassword carries no secret value: kept as object.
        assert!(dedupe_args(&frame(None)).is_object());
    }

    #[test]
    fn upsert_mcp_server_secrets_are_kept_only_as_a_keyed_digest() {
        let frame = |token: &str| Command::UpsertMcpServer {
            req_id: "r".into(),
            client_request_id: "k".into(),
            name: "linear".into(),
            server: goat2_contracts::McpServerInput::Http {
                enabled: true,
                url: "https://mcp.linear.app/sse".into(),
                headers: std::collections::BTreeMap::from([(
                    "Authorization".into(),
                    goat2_contracts::McpSecretInput::Value {
                        value: token.into(),
                    },
                )]),
            },
        };
        let kept = dedupe_args(&frame("Bearer MCP-SECRET-CANARY-1"));
        assert!(kept.is_string(), "expected keyed digest, got {kept}");
        assert!(!kept.to_string().contains("MCP-SECRET-CANARY-1"));
        assert_ne!(kept, dedupe_args(&frame("Bearer MCP-SECRET-CANARY-2")));
    }

    /// P3-T: the dedupe reruns only a refusal marked passing. The refusals given after work was
    /// done (the terminal UI failing to open once the engine session stopped, a registry answer
    /// that does not fit the wire, which can follow an install) are unmarked and replayed
    /// although their reason is `not_available`; the TUI hold, the child budget and the registry
    /// index refresh are marked and run again. The mark never changes the wire error.
    #[test]
    fn only_a_refusal_marked_passing_runs_again() {
        use crate::core::actor::{TUI_HOLDS, TUI_OPEN_FAILED};
        use crate::engine::acp::{REGISTRY_SHAPE_MISMATCH, RegistryRefusal};
        use goat2_engine_acp::registry::RegistryError;
        use goat2_engine_acp::registry::contracts::AcpRegistryOperationErrorReason as Why;

        let replayed: [Executed; 2] = [
            Err(Refusal::new(Reason::NotAvailable, TUI_OPEN_FAILED).into()),
            Err(registry_refusal(RegistryRefusal::ShapeMismatch)),
        ];
        for executed in &replayed {
            assert!(!passing_refusal(executed), "{executed:?}");
        }
        let Err(mismatch) = &replayed[1] else {
            unreachable!()
        };
        assert_eq!(
            mismatch.error,
            command_error(Reason::NotAvailable, REGISTRY_SHAPE_MISMATCH)
        );

        let rerun: [Executed; 3] = [
            Err(Refusal::passing(Reason::NotAllowed, TUI_HOLDS).into()),
            Err(Refused::passing(
                Reason::ChildBudget,
                crate::core::HostOptions::new(
                    std::path::PathBuf::new(),
                    1,
                    String::new(),
                    String::new(),
                )
                .child_budget_message(),
            )),
            Err(registry_refusal(RegistryRefusal::Failed(
                RegistryError::new(Why::RegistryUnavailable, "the index could not be fetched"),
            ))),
        ];
        for executed in &rerun {
            assert!(passing_refusal(executed), "{executed:?}");
        }
        let Err(hold) = &rerun[0] else { unreachable!() };
        assert_eq!(hold.error, command_error(Reason::NotAllowed, TUI_HOLDS));
    }

    #[test]
    fn fork_reconciliation_is_not_a_passing_refusal() {
        let refusal = Refused::fork_reconcile(command_error(Reason::Internal, "append failed"));
        assert!(!passing_refusal(&Err(refusal.clone())));
        assert!(refusal.reconcile_fork);
        assert_eq!(refusal.error.reason, "unknown_outcome");
        assert!(refusal.error.retryable);
    }

    #[test]
    fn dedupe_cache_evicts_lru_without_cliff_clear() {
        let mut cache = DedupeCache::with_capacity(4);
        let entry = |tag: &str| DedupeEntry {
            args: Some(serde_json::json!(tag)),
            rebuilt: None,
            reply: Ok(CommandValue::default()),
            rerun: false,
        };
        for key in ["k1", "k2", "k3", "k4"] {
            cache.insert(key.into(), entry(key));
        }
        assert_eq!(cache.len(), 4);
        // Touch k1 so k2 becomes the least recently used entry.
        assert!(cache.get("k1").is_some());
        cache.insert("k5".into(), entry("k5"));
        assert_eq!(cache.len(), 4);
        assert!(cache.contains_key("k1"), "recently accessed entry kept");
        assert!(!cache.contains_key("k2"), "oldest unused entry evicted");
        assert!(cache.contains_key("k3"));
        assert!(cache.contains_key("k4"));
        assert!(cache.contains_key("k5"));

        // Sustained overflow keeps the most recent 4 entries instead of clearing all.
        for i in 0..100 {
            let key = format!("seq-{i}");
            cache.insert(key.clone(), entry(&key));
        }
        assert_eq!(cache.len(), 4);
        for i in 96..100 {
            assert!(cache.contains_key(&format!("seq-{i}")));
        }
    }

    #[test]
    fn rebuilt_dedupe_entry_matches_original_send_and_rejects_mismatched_args() {
        let thread_id = ThreadId::new("thr-1");
        let entry = DedupeEntry {
            args: None,
            rebuilt: Some(RebuiltInput {
                thread_id: thread_id.clone(),
                text: "hello".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                first_input: true,
                project_id: None,
                model_override: None,
            }),
            reply: Ok(CommandValue {
                thread_id: Some(thread_id.clone()),
                input_id: Some(goat2_contracts::InputId::new("in-1")),
                ..Default::default()
            }),
            rerun: false,
        };
        let same_send = Command::SendInput {
            machine: None,
            req_id: "r1".into(),
            client_request_id: "c1".into(),
            thread_id: thread_id.clone(),
            text: "hello".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            context_records: None,
            model_override: None,
        };
        let diff_text = Command::SendInput {
            machine: None,
            req_id: "r2".into(),
            client_request_id: "c1".into(),
            thread_id: thread_id.clone(),
            text: "other".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            context_records: None,
            model_override: None,
        };
        let diff_cmd = Command::StopThread {
            machine: None,
            req_id: "r3".into(),
            client_request_id: "c1".into(),
            thread_id: thread_id.clone(),
        };
        let dummy = serde_json::Value::Null;
        assert!(entry.matches(&same_send, &dummy));
        assert!(!entry.matches(&diff_text, &dummy));
        assert!(!entry.matches(&diff_cmd, &dummy));

        // Explicit args: None without rebuilt metadata stays preserved as wildcard.
        let wildcard = DedupeEntry {
            args: None,
            rebuilt: None,
            reply: Ok(CommandValue::default()),
            rerun: false,
        };
        assert!(wildcard.matches(&diff_cmd, &dummy));
    }

    #[tokio::test]
    async fn change_thread_sanitizes_provider_options_before_switch_provider() {
        use std::collections::BTreeMap;
        use std::time::Duration;

        use goat2_contracts::{
            ClientFrame, ProviderOptionSelection, ProviderOptionSelectionValue, ProviderProbeResult,
        };

        use crate::core::HostOptions;
        use crate::engine::EngineFactory;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;

        let codex_probe: ProviderProbeResult = serde_json::from_value(serde_json::json!({
            "installed": true,
            "version": "1.0",
            "status": "ready",
            "auth": { "status": "authenticated" },
            "models": [{
                "slug": "gpt-6.1-terra",
                "name": "GPT 6.1 Terra",
                "isCustom": false,
                "isDefault": true,
                "capabilities": {
                    "optionDescriptors": [
                        {
                            "type": "select",
                            "id": "reasoningEffort",
                            "label": "Reasoning",
                            "role": "reasoning",
                            "options": [
                                {"id": "low", "label": "Low"},
                                {"id": "high", "label": "High"},
                                {"id": "xhigh", "label": "Extra High"}
                            ]
                        },
                        {
                            "type": "select",
                            "id": "serviceTier",
                            "label": "Tier",
                            "options": [
                                {"id": "standard", "label": "Standard"},
                                {"id": "priority", "label": "Priority"}
                            ]
                        }
                    ]
                }
            }],
            "checkedAt": "2026-12-02T00:00:00Z"
        }))
        .unwrap();

        let target_probe: ProviderProbeResult = serde_json::from_value(serde_json::json!({
            "installed": true,
            "version": "1.0",
            "status": "ready",
            "auth": { "status": "authenticated" },
            "models": [
                {
                    "slug": "model-effort",
                    "name": "Model Effort",
                    "isCustom": false,
                    "isDefault": true,
                    "capabilities": {
                        "optionDescriptors": [{
                            "type": "select",
                            "id": "effort",
                            "label": "Effort",
                            "role": "reasoning",
                            "options": [
                                {"id": "low", "label": "Low"},
                                {"id": "medium", "label": "Medium"},
                                {"id": "high", "label": "High"}
                            ]
                        }]
                    }
                },
                {
                    "slug": "model-plain",
                    "name": "Model Plain",
                    "isCustom": false,
                    "isDefault": false,
                    "capabilities": null
                }
            ],
            "checkedAt": "2026-12-02T00:00:00Z"
        }))
        .unwrap();

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let codex = FakeEngine::new(FakeScript::default());
        codex.set_probe(Ok(codex_probe));
        let other = FakeEngine::new(FakeScript::default());
        other.set_probe(Ok(target_probe));
        let factories: BTreeMap<String, Arc<dyn EngineFactory>> = [
            (
                "codex".to_owned(),
                Arc::new(codex) as Arc<dyn EngineFactory>,
            ),
            (
                "claudeAgent".to_owned(),
                Arc::new(other) as Arc<dyn EngineFactory>,
            ),
        ]
        .into_iter()
        .collect();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
        };
        let host = Host::open_with_factories(
            opts,
            Arc::new(store),
            factories,
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.command(ClientFrame::RefreshProviders {
            cwd: None,
            req_id: "r".into(),
            client_request_id: "rp-sanitize".into(),
            instance_id: None,
            refresh_models: None,
            machine: None,
        })
        .await
        .unwrap();

        let source_options = vec![
            ProviderOptionSelection {
                id: "reasoningEffort".into(),
                value: ProviderOptionSelectionValue::Text("high".into()),
            },
            ProviderOptionSelection {
                id: "serviceTier".into(),
                value: ProviderOptionSelectionValue::Text("priority".into()),
            },
        ];

        // 1. Started thread switching providers via Msg::SwitchProvider remaps compatible
        //    reasoning effort and drops source-only options.
        let started_id = host
            .command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: "start-san-1".into(),
                kind: ThreadKind::User,
                title: Some("sanitize started".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-6.1-terra".into(),
                    options: Some(source_options.clone()),
                }),
                runtime_mode: None,
                cwd: Some("/tmp".into()),
                text: Some("first turn".into()),
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            while host
                .store()
                .fold(&started_id)
                .is_none_or(|f| f.counters.runs == 0 || f.active_run_id.is_some())
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("initial turn completed");

        let other: Command = serde_json::from_value(serde_json::json!({
            "type":"start_thread", "reqId":"r", "clientRequestId":"switch-other-start",
            "kind":"user", "modelSelection":{"instanceId":"codex", "model":"gpt-6.1-terra"}
        }))
        .unwrap();
        let other_id = host.command(other).await.unwrap().thread_id.unwrap();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        MEMORY_TEST_PAUSE.lock().unwrap().insert(
            format!("switch-pause:{started_id}"),
            MergeTestPause {
                entered: entered_tx,
                release: release_rx,
            },
        );
        let switching_host = host.clone();
        let switching_id = started_id.clone();
        let switching_options = source_options.clone();
        let switching = tokio::spawn(async move {
            switching_host
                .command(ClientFrame::ChangeThread {
                    machine: None,
                    interaction_mode: None,
                    req_id: "r".into(),
                    client_request_id: "switch-to-effort".into(),
                    thread_id: switching_id,
                    model_selection: Some(ModelSelection {
                        instance_id: ProviderInstanceId::new("claudeAgent"),
                        model: "model-effort".into(),
                        options: Some(switching_options),
                    }),
                    runtime_mode: None,
                    follow_up_mode: None,
                })
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), entered_rx)
            .await
            .unwrap()
            .unwrap();
        let same: Command = serde_json::from_value(serde_json::json!({
            "type":"send_input", "reqId":"same", "clientRequestId":"switch-same-send",
            "threadId":started_id, "text":"same-thread queued", "mode":"followup"
        }))
        .unwrap();
        let other: Command = serde_json::from_value(serde_json::json!({
            "type":"send_input", "reqId":"other", "clientRequestId":"switch-other-send",
            "threadId":other_id, "text":"other-thread input", "mode":"followup"
        }))
        .unwrap();
        let same_host = host.clone();
        let mut same_task = tokio::spawn(async move { same_host.command(same).await });
        let same_result = tokio::time::timeout(Duration::from_millis(100), &mut same_task).await;
        let begin = std::time::Instant::now();
        let other_result =
            tokio::time::timeout(Duration::from_millis(500), host.command(other)).await;
        eprintln!("other thread send while switching: {:?}", begin.elapsed());
        let _ = release_tx.send(());
        assert!(
            same_result.is_err(),
            "same-thread input bypassed the actor switch"
        );
        assert!(other_result.is_ok(), "other-thread input blocked by switch");
        other_result.unwrap().unwrap();
        switching.await.unwrap().unwrap();
        same_task.await.unwrap().unwrap();

        let card = host.store().card(&started_id).unwrap();
        assert_eq!(card.engine.provider_instance_id.as_str(), "claudeAgent");
        assert_eq!(card.engine.model_selection.model, "model-effort");
        assert_eq!(
            card.engine.model_selection.options,
            Some(vec![ProviderOptionSelection {
                id: "effort".into(),
                value: ProviderOptionSelectionValue::Text("high".into()),
            }])
        );
        assert!(
            host.store()
                .read_after(&started_id, 0)
                .unwrap()
                .iter()
                .any(|l| matches!(
                    &l.event,
                    LogEvent::ProviderSwitched(s)
                        if s.provider_instance_id.as_str() == "claudeAgent"
                            && s.model_selection.options
                                == Some(vec![ProviderOptionSelection {
                                    id: "effort".into(),
                                    value: ProviderOptionSelectionValue::Text("high".into()),
                                }])
                )),
            "ProviderSwitched event must record sanitized options"
        );

        // 2. Switching to a target model with no optionDescriptors strips incompatible source
        //    options completely instead of leaking `reasoningEffort`.
        host.command(ClientFrame::ChangeThread {
            machine: None,
            interaction_mode: None,
            req_id: "r".into(),
            client_request_id: "switch-back-codex".into(),
            thread_id: started_id.clone(),
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: None,
            follow_up_mode: None,
        })
        .await
        .unwrap();
        host.command(ClientFrame::ChangeThread {
            machine: None,
            interaction_mode: None,
            req_id: "r".into(),
            client_request_id: "switch-to-plain".into(),
            thread_id: started_id.clone(),
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("claudeAgent"),
                model: "model-plain".into(),
                options: Some(vec![ProviderOptionSelection {
                    id: "reasoningEffort".into(),
                    value: ProviderOptionSelectionValue::Text("xhigh".into()),
                }]),
            }),
            runtime_mode: None,
            follow_up_mode: None,
        })
        .await
        .unwrap();
        let card = host.store().card(&started_id).unwrap();
        assert_eq!(card.engine.provider_instance_id.as_str(), "claudeAgent");
        assert_eq!(card.engine.model_selection.model, "model-plain");
        assert_eq!(card.engine.model_selection.options, None);

        // 3. Unstarted thread cross-provider move also sanitizes incompatible options.
        let unstarted_id = host
            .command(ClientFrame::StartThread {
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: "r".into(),
                client_request_id: "start-san-unstarted".into(),
                kind: ThreadKind::User,
                title: Some("sanitize unstarted".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: "gpt-6.1-terra".into(),
                    options: Some(source_options.clone()),
                }),
                runtime_mode: None,
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();
        host.command(ClientFrame::ChangeThread {
            machine: None,
            interaction_mode: None,
            req_id: "r".into(),
            client_request_id: "move-unstarted-plain".into(),
            thread_id: unstarted_id.clone(),
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("claudeAgent"),
                model: "model-plain".into(),
                options: Some(source_options),
            }),
            runtime_mode: None,
            follow_up_mode: None,
        })
        .await
        .unwrap();
        let unstarted_card = host.store().card(&unstarted_id).unwrap();
        assert_eq!(
            unstarted_card.engine.provider_instance_id.as_str(),
            "claudeAgent"
        );
        assert_eq!(unstarted_card.engine.model_selection.options, None);

        host.shutdown().await;
    }

    #[tokio::test]
    async fn managed_secrets_commands_are_metadata_only_and_never_leak_canary() {
        use crate::api::WsHost;
        use goat2_contracts::{AgentSurfaceErrorCode, HostFrame, SecretPlaintext, SecretScope};

        const CANARY_A: &str = "canary-super-secret-value-9f8e7d6c";
        const CANARY_B: &str = "canary-rotated-secret-value-1a2b3c4d";

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open_unsynced(dir.path()).unwrap();
        let host = Host::open(
            crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(
                crate::engine::fake::FakeScript::default(),
            )),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();

        // 1. Initial list is empty.
        let listed_empty = host
            .command(Command::ListSecrets {
                req_id: "r-list-0".into(),
                client_request_id: "cid-list-0".into(),
            })
            .await
            .unwrap();
        assert_eq!(
            listed_empty.secrets.as_deref().map(Vec::as_slice),
            Some(&[][..])
        );

        // 2. Create secret returns metadata only; canary never appears in wire frame or dedupe cache.
        let created_val = host
            .command(Command::CreateSecret {
                req_id: "r-create-1".into(),
                client_request_id: "cid-create-1".into(),
                name: "OPENAI_API_KEY".into(),
                scope: SecretScope::Provider,
                domain: Some("api.openai.com".into()),
                description: Some("Primary provider credential".into()),
                value: SecretPlaintext::new(CANARY_A),
            })
            .await
            .unwrap();
        let create_frame = HostFrame::command_ok("r-create-1", created_val.clone());
        let create_wire = serde_json::to_string(&create_frame).unwrap();
        assert!(!create_wire.contains(CANARY_A), "{create_wire}");
        let entry = created_val.secret.expect("secret metadata entry");
        assert_eq!(entry.name, "OPENAI_API_KEY");
        assert_eq!(entry.scope, SecretScope::Provider);
        assert_eq!(entry.domain.as_deref(), Some("api.openai.com"));
        assert!(entry.rotated_at.is_none());
        assert!(
            !host
                .inner
                .dedupe
                .lock()
                .unwrap()
                .entries
                .contains_key("cid-create-1"),
            "create_secret must bypass DedupeCache"
        );

        // 3. Duplicate create fails with already_exists and never echoes canary.
        let dup_err = host
            .command(Command::CreateSecret {
                req_id: "r-create-dup".into(),
                client_request_id: "cid-create-dup".into(),
                name: "openai_api_key".into(),
                scope: SecretScope::Global,
                domain: None,
                description: None,
                value: SecretPlaintext::new(CANARY_B),
            })
            .await
            .unwrap_err();
        assert_eq!(dup_err.code, AgentSurfaceErrorCode::Conflict);
        assert_eq!(dup_err.reason, "already_exists");
        let dup_wire =
            serde_json::to_string(&HostFrame::command_err("r-create-dup", dup_err)).unwrap();
        assert!(!dup_wire.contains(CANARY_A));
        assert!(!dup_wire.contains(CANARY_B));

        // 4. List returns metadata only; zero canary leakage.
        let listed = host
            .command(Command::ListSecrets {
                req_id: "r-list-1".into(),
                client_request_id: "cid-list-1".into(),
            })
            .await
            .unwrap();
        let list_wire =
            serde_json::to_string(&HostFrame::command_ok("r-list-1", listed.clone())).unwrap();
        assert!(!list_wire.contains(CANARY_A));
        assert_eq!(listed.secrets.as_deref().map(Vec::len), Some(1));

        // 5. Rotate updates rotatedAt and returns metadata only; zero canary leakage.
        let rotated = host
            .command(Command::RotateSecret {
                req_id: "r-rot-1".into(),
                client_request_id: "cid-rot-1".into(),
                id: entry.id.clone(),
                value: SecretPlaintext::new(CANARY_B),
            })
            .await
            .unwrap();
        let rot_wire =
            serde_json::to_string(&HostFrame::command_ok("r-rot-1", rotated.clone())).unwrap();
        assert!(!rot_wire.contains(CANARY_A));
        assert!(!rot_wire.contains(CANARY_B));
        assert!(rotated.secret.as_ref().unwrap().rotated_at.is_some());

        // 6. Error paths (invalid name, missing rotate id) never leak canary.
        let bad_name_err = host
            .command(Command::CreateSecret {
                req_id: "r-bad-name".into(),
                client_request_id: "cid-bad-name".into(),
                name: "../bad/name".into(),
                scope: SecretScope::Global,
                domain: None,
                description: None,
                value: SecretPlaintext::new(CANARY_A),
            })
            .await
            .unwrap_err();
        assert_eq!(bad_name_err.code, AgentSurfaceErrorCode::InvalidRequest);
        assert_eq!(bad_name_err.reason, "invalid_name");
        assert!(!format!("{bad_name_err:?}").contains(CANARY_A));

        let missing_err = host
            .command(Command::RotateSecret {
                req_id: "r-missing".into(),
                client_request_id: "cid-missing".into(),
                id: "sec_00000000000000000000000000000000".into(),
                value: SecretPlaintext::new(CANARY_B),
            })
            .await
            .unwrap_err();
        assert_eq!(missing_err.code, AgentSurfaceErrorCode::NotFound);
        assert_eq!(missing_err.reason, "secret_not_found");
        assert!(!format!("{missing_err:?}").contains(CANARY_B));

        // 7. Revoke deletes secret and removes it from subsequent list.
        let revoked = host
            .command(Command::RevokeSecret {
                req_id: "r-rev-1".into(),
                client_request_id: "cid-rev-1".into(),
                id: entry.id.clone(),
            })
            .await
            .unwrap();
        assert_eq!(
            revoked.revoked_secret_id.as_deref().map(String::as_str),
            Some(entry.id.as_str())
        );

        let listed_after = host
            .command(Command::ListSecrets {
                req_id: "r-list-2".into(),
                client_request_id: "cid-list-2".into(),
            })
            .await
            .unwrap();
        assert_eq!(
            listed_after.secrets.as_deref().map(Vec::as_slice),
            Some(&[][..])
        );

        // Confirm on-disk metadata file never contains any canary.
        let index_text =
            std::fs::read_to_string(dir.path().join("secrets/managed-secrets.json")).unwrap();
        assert!(!index_text.contains(CANARY_A));
        assert!(!index_text.contains(CANARY_B));
    }

    #[tokio::test]
    async fn df411_update_settings_persists_and_broadcasts_cua_strict_input_guards() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open_unsynced(dir.path()).unwrap();
        let host = Host::open(
            crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(
                crate::engine::fake::FakeScript::default(),
            )),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let watch_rx = host.watch_settings().expect("settings watch");
        assert!(host.inner.settings.get().cua_strict_input_guards);
        assert!(watch_rx.borrow().cua_strict_input_guards);

        let disable: Command = serde_json::from_value(serde_json::json!({
            "type": "update_settings",
            "reqId": "r-df411-off",
            "clientRequestId": "cid-df411-off",
            "cuaStrictInputGuards": false
        }))
        .expect("deserialize UpdateSettings with cuaStrictInputGuards: false");
        host.command(disable).await.expect("disable strict guards");
        assert!(!host.inner.settings.get().cua_strict_input_guards);
        assert!(!watch_rx.borrow().cua_strict_input_guards);

        let enable: Command = serde_json::from_value(serde_json::json!({
            "type": "update_settings",
            "reqId": "r-df411-on",
            "clientRequestId": "cid-df411-on",
            "cuaStrictInputGuards": true
        }))
        .expect("deserialize UpdateSettings with cuaStrictInputGuards: true");
        host.command(enable).await.expect("enable strict guards");
        assert!(host.inner.settings.get().cua_strict_input_guards);
        assert!(watch_rx.borrow().cua_strict_input_guards);
    }
}
