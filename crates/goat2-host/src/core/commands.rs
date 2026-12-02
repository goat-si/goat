//! UI commands (`ClientFrame` command variants) and the [WsHost] implementation.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::limits::BLOB_THRESHOLD_BYTES;
use goat2_contracts::{
    BotId, BotProfile, BotRole, ChatAttachment, ChildStarted, EngineConfig, FollowUpMode,
    InputSource, ItemId, LogEvent, ModelSelection, ParentRef, ProviderInstanceId, RunId,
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

/// Arguments recovered from an `input.accepted` log line at startup so a retry matches the
/// original send (or initial `start_thread`) while mismatched arguments or another command fail
/// with `idempotency_conflict`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RebuiltInput {
    pub thread_id: ThreadId,
    pub text: String,
    pub attachments: Vec<ChatAttachment>,
    pub first_input: bool,
    /// The thread's project (thread.created): a resent start_thread that names another project
    /// is not this start.
    pub project_id: Option<goat2_contracts::ProjectId>,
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
                    ..
                } => {
                    *thread_id == rebuilt.thread_id
                        && *text == rebuilt.text
                        && same_sent_attachments(
                            attachments.as_deref().unwrap_or(&[]),
                            &rebuilt.attachments,
                        )
                }
                // C5-36: a resent start with other attachments is not this start (review P1)
                Command::StartThread {
                    text,
                    project_id,
                    attachments,
                    ..
                } => {
                    rebuilt.first_input
                        && text.as_deref().unwrap_or("") == rebuilt.text.as_str()
                        && *project_id == rebuilt.project_id
                        && same_sent_attachments(
                            attachments.as_deref().unwrap_or(&[]),
                            &rebuilt.attachments,
                        )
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
    order: VecDeque<(String, u64)>,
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
            order: VecDeque::new(),
            seq: 0,
            capacity,
        }
    }

    pub fn get(&mut self, key: &str) -> Option<DedupeEntry> {
        let (entry_seq, entry) = self.entries.get_mut(key)?;
        self.seq = self.seq.wrapping_add(1);
        *entry_seq = self.seq;
        self.order.push_back((key.to_owned(), self.seq));
        let out = entry.clone();
        self.compact_order();
        Some(out)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.contains_key(key)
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
        self.seq = self.seq.wrapping_add(1);
        let seq = self.seq;
        self.entries.insert(key.clone(), (seq, entry));
        self.order.push_back((key, seq));
        self.evict_overflow();
        self.compact_order();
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
            }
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
    pub(super) fn passing(reason: Reason, message: impl Into<String>) -> Self {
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
    dedupe.insert(
        key,
        DedupeEntry {
            args: Some(args),
            rebuilt: None,
            reply: cached,
            rerun,
        },
    );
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
    if !host.send(id, make(tx)) {
        return Err(Refusal::new(
            Reason::ThreadNotFound,
            format!("thread {id} not found"),
        ));
    }
    rx.await
        .unwrap_or_else(|_| Err(Refusal::new(Reason::Internal, "the thread's actor stopped")))
}

/// Settings for a new thread.
pub(crate) struct NewThread {
    pub kind: ThreadKind,
    pub title: String,
    pub bot_id: Option<BotId>,
    pub parent: Option<ParentRef>,
    pub launched_by: Option<goat2_contracts::LaunchLineage>,
    pub side_chat_of: Option<ThreadId>,
    pub engine: EngineConfig,
    /// The project the thread belongs to (C5-22 `start_thread` projectId).
    pub project_id: Option<goat2_contracts::ProjectId>,
}

/// Create a thread; `id` = a derived id (idempotency key) or a new random one.
pub(crate) fn create_thread(
    host: &Host,
    id: Option<ThreadId>,
    t: NewThread,
) -> Result<ThreadCard, StoreError> {
    let id = id.unwrap_or_else(|| ThreadId::new(new_id("thr")));
    let follow_up_mode = match &t.kind {
        ThreadKind::Bot | ThreadKind::Unknown(_) => FollowUpMode::Followup,
        ThreadKind::Worker | ThreadKind::User => FollowUpMode::Steer,
    };
    let appended = host.create(
        &id,
        ThreadCreated {
            kind: t.kind,
            title: t.title,
            project_id: t.project_id,
            bot_id: t.bot_id,
            parent: t.parent,
            launched_by: t.launched_by,
            side_chat_of: t.side_chat_of,
            forked_from: None,
            engine_ref: None,
            workspace: None,
            client_request_id: None,
            request_hash: None,
            engine: t.engine,
            follow_up_mode,
        },
    )?;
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
    // Defense-in-depth (docs/structure/71 I-3): secret answers bypass the dedupe cache altogether and
    // must never even be serialized into a temporary JSON value here.
    if matches!(frame, Command::AnswerSecretRequest { .. }) {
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

pub(crate) async fn handle(host: &Host, frame: Command) -> CommandReply {
    handle_for_connection(host, 0, None, frame).await
}

pub(crate) async fn handle_for_connection(
    host: &Host,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    frame: Command,
) -> CommandReply {
    Box::pin(handle_merge_back_inner(
        host, frame, None, conn_id, conn_alive,
    ))
    .await
}

pub(crate) async fn handle_merge_back_for(
    host: &Host,
    frame: Command,
    caller_run: Option<CallerRun>,
) -> CommandReply {
    // The command future is large (every command's state machine plus CommandValue); boxing it keeps
    // it off the caller's stack, so a caller's own future stays small (C5-36: merge_back tests had
    // reached the 2 MiB test-thread stack on Linux debug builds).
    Box::pin(handle_merge_back_inner(host, frame, caller_run, 0, None)).await
}

async fn handle_merge_back_inner(
    host: &Host,
    frame: Command,
    caller_run: Option<CallerRun>,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
) -> CommandReply {
    // refresh_providers answers within REFRESH_ANSWER_WITHIN of its arrival.
    let arrived = tokio::time::Instant::now();
    // A secret answer bypasses DedupeCache, in_flight, and command_lock completely (docs/structure/71
    // I-3): values are never serialized into dedupe args, logged, written to goat.jsonl, or echoed
    // in replies. Per-request serialization happens inside SecretRequests::answer.
    if let Command::AnswerSecretRequest {
        client_request_id,
        thread_id,
        request_id,
        answer,
        ..
    } = frame
    {
        if client_request_id.is_empty() {
            return Err(command_error(
                Reason::InvalidRequest,
                "clientRequestId is empty",
            ));
        }
        return answer_secret_request(host, thread_id, request_id, answer).await;
    }
    let Some(key) = frame.client_request_id().map(str::to_owned) else {
        return Err(command_error(Reason::InvalidRequest, "not a command frame"));
    };
    if key.is_empty() {
        return Err(command_error(
            Reason::InvalidRequest,
            "clientRequestId is empty",
        ));
    }
    // A status lookup is a read: its key is reserved with its arguments like the files reads (another
    // command or other arguments under it conflict), and each identical use asks again (review P1).
    // C5-39 list_worktrees: a read like the status lookup below (key reserved with its arguments,
    // every identical use scans again).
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
    // C5-47: reserve the read even while the handler is unavailable, so identical requests
    // rerun and a different thread or command cannot reuse the key.
    if let Command::ListComputerUseApps { thread_id, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        return Box::pin(list_computer_use_apps(host, thread_id.clone())).await;
    }
    // G37: zero-prompt desktop apps & windows listing for `@` picker (reserved read).
    if let Command::ListDesktopApps { thread_id, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        return Box::pin(list_desktop_apps(host, thread_id.clone())).await;
    }
    if let Command::GetThreadWorkspaceStatus { thread_id, .. } = &frame {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        let status = crate::worktree::restore::get_thread_workspace_status(host, thread_id).await;
        return Ok(CommandValue {
            thread_workspace_status: Some(status),
            ..CommandValue::default()
        });
    }
    // P3-G forge & Git status reads: key reserved with arguments, every identical repeat reads afresh.
    let frame = match crate::forge::ws::take_read_frame(frame) {
        Ok(taken) => {
            crate::api::WsHost::reserve_read(host, &key, taken.args()).await?;
            return crate::forge::ws::execute_read(host, &host.inner.forge, taken.request).await;
        }
        Err(frame) => frame,
    };
    // C5-38: a read (the key is reserved with its arguments as above, and each identical use asks
    // the driver again, so a grant turned on since is never hidden behind a cached answer).
    if matches!(frame, Command::ComputerUsePermissions { .. }) && crate::cua::status::serves() {
        crate::api::WsHost::reserve_read(host, &key, dedupe_args(&frame)).await?;
        let enabled = host.inner.settings.get().computer_use_enabled;
        let busy = crate::cua::driver::is_helper_busy();
        let (launch, diagnostic) =
            crate::cua::status::resolve_launch_for(&host.inner.opts.data_dir, busy).await;
        let mut perms = crate::cua::status::read_with_meta(launch, enabled, diagnostic).await;
        let app_diag = host.screen_app_diagnostic(&ThreadId::new("_host")).await;
        if perms.diagnostic_reason.is_none() && !app_diag.available && !app_diag.message.is_empty()
        {
            perms.diagnostic_reason = Some(app_diag.message);
        }
        return Ok(CommandValue {
            computer_use_permissions: Some(perms),
            ..CommandValue::default()
        });
    }
    if matches!(frame, Command::MergeBack { .. }) {
        let guard = host.inner.command_lock.lock().await;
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
                            unknown_on_drop: true,
                        };
                        #[cfg(test)]
                        if !pause_test_merge(&owned_host, &key).await {
                            return;
                        }
                        let executed = merge_back(&owned_host, frame, caller_run).await;
                        let _guard = owned_host.inner.command_lock.lock().await;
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
        return reply.map(|mut value| {
            if deduped {
                value.deduped = Some(true);
            }
            value
        });
    }
    // refresh_providers has its own path: never the command lock (see refresh_command).
    if matches!(frame, Command::RefreshProviders { .. }) {
        return refresh_command(host, frame, key, arrived).await;
    }
    let mut guard = host.inner.command_lock.lock().await;
    let args = dedupe_args(&frame);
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
            guard = host.inner.command_lock.lock().await;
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
            unknown_on_drop: false,
        };
        let executed = execute(host, frame, arrived, conn_id, conn_alive.as_ref()).await;
        let rerun = passing_refusal(&executed)
            || matches!(&executed, Err(refused) if refused.reconcile_fork);
        let reply = executed.map_err(|refused| refused.error);
        let _guard = host.inner.command_lock.lock().await;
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
        let _guard = host.inner.command_lock.lock().await;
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
        // Reserve the clientRequestId BEFORE dropping `command_lock` so any concurrent command
        // reusing this key with different arguments is rejected as `idempotency_conflict` while
        // a desktop tab relay round-trip is in flight. `rerun: true` ensures repeats always
        // re-execute state-free and `insert_if_absent` never evicts existing entries on repeat.
        host.inner.dedupe.lock().expect("dedupe").insert_if_absent(
            key,
            DedupeEntry {
                args: Some(args),
                rebuilt: None,
                reply: Ok(CommandValue::default()),
                rerun: true,
            },
        );
        drop(guard);
        return Box::pin(handoff_take_over(host, &thread_id, &request_id)).await;
    }
    // External work runs outside the lock so other commands can proceed.
    let unlocked = matches!(
        frame,
        Command::SearchAcpRegistry { .. }
            | Command::PrepareAcpRegistryAgent { .. }
            | Command::RescanGlobalSkills { .. }
            | Command::TerminalOpenTui { .. }
            | Command::WorkspaceWriteFile { .. }
            | Command::GetTurnItem { .. }
            | Command::CreateAssetUrl { .. }
            | Command::McpAppRequest { .. }
            // Waits up to stop_agents_wait for runs to end: never under the command lock.
            | Command::StopAgents { .. }
            // git, a snapshot and a folder move (P5-W): never under the command lock.
            | Command::RemoveWorktree { .. }
            | Command::RestoreThreadWorkspace { .. }
            | Command::RevertCheckpoint { .. }
            // Local Git commit/push/create-PR & branch ops (P3-G): serialized per-repo, never under the command lock.
            | Command::GitRunAction { .. }
            | Command::GitCreateBranch { .. }
            | Command::GitCheckoutBranch { .. }
            | Command::GitDeleteBranch { .. }
            | Command::RunStorageCleanup { .. }
            | Command::RespondWorktreeCleanupPreview { .. }
            // Pen 2 remote machine open/interest may dial a remote peer: never under the command lock.
            | Command::OpenMachine { .. }
            | Command::SetMachineInterest { .. }
    );
    let (guard, answered) = if alongside {
        // Not registered: the first call's entry stays the one repeats see.
        drop(guard);
        (None, None)
    } else if unlocked {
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
        unknown_on_drop: matches!(
            frame,
            Command::GitRunAction { .. }
                | Command::GitCreateBranch { .. }
                | Command::GitCheckoutBranch { .. }
                | Command::GitDeleteBranch { .. }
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
            | Command::McpAppRequest {
                request: goat2_contracts::McpAppRequestBody::ToolInfo { .. }
                    | goat2_contracts::McpAppRequestBody::ReadResource { .. }
                    | goat2_contracts::McpAppRequestBody::UpdateModelContext { .. },
                ..
            }
    );
    // MCP thread.send_attachments: the person's send_input arm, with the calling run checked by the
    // thread's actor when it admits the input (see [send_with_attachments]).
    let executed = match caller_run {
        Some(caller) if matches!(frame, Command::SendInput { .. }) => {
            Box::pin(execute_send_for(host, frame, caller)).await
        }
        _ => execute(host, frame, arrived, conn_id, conn_alive.as_ref()).await,
    };
    let _guard = match guard {
        Some(guard) => guard,
        None => host.inner.command_lock.lock().await,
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
struct MergeTestPause {
    entered: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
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
        unknown_on_drop: false,
    };
    let executed = execute(host, frame, arrived, 0, None).await;
    let reply = remember(host, key.clone(), args, executed, false, false);
    finish.answer(reply.clone());
    reply
}

/// Ends an in-flight entry: with the reply, or (dropped unanswered) with an error for waiters.
struct FinishInFlight<'a> {
    host: &'a Host,
    key: &'a str,
    answered: Option<tokio::sync::watch::Sender<Option<CommandReply>>>,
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
    let InputAck { input_id, run_id } = ask(host, thread_id, |tx| Msg::Input(input, tx)).await?;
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
async fn send_with_attachments(
    host: &Host,
    thread_id: ThreadId,
    text: String,
    mode: goat2_contracts::InputMode,
    attachments: Vec<ChatAttachment>,
    client_request_id: String,
    caller_run: Option<CallerRun>,
) -> Executed {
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
            mode: Some(mode),
            client_request_id,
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
        ..
    } = frame
    else {
        unreachable!("only send_input reaches here")
    };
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
        client_request_id,
        Some(caller_run),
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
        mode: Some(InputMode::Followup),
        client_request_id: client_request_id.clone(),
        kind: Some(InputKind::MergeBack),
        source: Some(selected),
        request_hash: Some(digest),
        target_boundary: Some(cursor),
        caller_run,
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
) -> Executed {
    let part = execute_part(&frame);
    execute_boxed(part, host, frame, arrived, conn_id, conn_alive).await
}

/// The part of [execute] that holds this command's arms.
fn execute_part(frame: &Command) -> u8 {
    match frame {
        Command::ForgetMachine { .. }
        | Command::ForkThread { .. }
        | Command::TrustMachine { .. }
        | Command::WorkspaceWriteFile { .. } => 0,
        Command::OpenMachine { .. }
        | Command::SetMachineInterest { .. }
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
        | Command::StopThread { .. } => 3,
        Command::ArchiveThread { .. }
        | Command::DeleteThread { .. }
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
        | Command::RefreshProviders { .. }
        | Command::RestoreBot { .. }
        | Command::SetProviderInstance { .. }
        | Command::UpdateBot { .. }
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
        | Command::CreateProject { .. }
        | Command::DeleteProject { .. }
        | Command::GetTurnItem { .. }
        | Command::HandoffWorktree { .. }
        | Command::MarkRead { .. }
        | Command::OpenProjectFolder { .. }
        | Command::RetryThread { .. }
        | Command::UpdateProject { .. } => 8,
        Command::RemoveMcpServer { .. }
        | Command::RescanGlobalSkills { .. }
        | Command::UpdateSettings { .. }
        | Command::UpsertMcpServer { .. } => 9,
        Command::RemoveGlobalSkill { .. }
        | Command::SubscribeFleet { .. }
        | Command::SubscribeFleetSummary { .. }
        | Command::SubscribePhones { .. }
        | Command::SubscribeStorageCleanup { .. }
        | Command::SubscribeProviders { .. }
        | Command::SubscribeInbox { .. }
        | Command::SubscribeAttention { .. }
        | Command::SubscribeSettings { .. }
        | Command::SubscribeUsage { .. }
        | Command::QueryUsage { .. }
        | Command::SubscribeProjects { .. }
        | Command::SubscribeHostStatus { .. }
        | Command::SubscribeMemory { .. }
        | Command::AnswerSecretRequest { .. }
        | Command::McpAppRequest { .. }
        | Command::SubscribeCards { .. }
        | Command::SubscribeThread { .. }
        | Command::Unsubscribe { .. }
        | Command::ReadPage { .. }
        | Command::ResyncItem { .. }
        | Command::VcsDiff { .. }
        | Command::VcsPatch { .. }
        | Command::TerminalOpen { .. }
        | Command::TerminalList { .. }
        | Command::TerminalClose { .. }
        | Command::TerminalClear { .. }
        | Command::TerminalRestart { .. }
        | Command::ListRefs { .. }
        | Command::GitStatus { .. }
        | Command::GitRunAction { .. }
        | Command::GitCreateBranch { .. }
        | Command::GitCheckoutBranch { .. }
        | Command::GitDeleteBranch { .. }
        | Command::ForgeProviders { .. }
        | Command::PullRequestGet { .. }
        | Command::ThreadPullRequest { .. }
        | Command::SubscribePullRequest { .. }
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
        | Command::MemoryRebuildIndex { .. } => 11,
        Command::ListScheduledTasks { .. }
        | Command::CreateScheduledTask { .. }
        | Command::UpdateScheduledTask { .. }
        | Command::DeleteScheduledTask { .. }
        | Command::RunScheduledTask { .. } => 12,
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
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Executed> + Send + 'a>> {
    match part {
        0 => Box::pin(execute_0(host, frame, arrived)),
        1 => Box::pin(execute_1(host, frame, arrived, conn_id, conn_alive)),
        2 => Box::pin(execute_2(host, frame, arrived)),
        3 => Box::pin(execute_3(host, frame, arrived)),
        4 => Box::pin(execute_4(host, frame, arrived)),
        5 => Box::pin(execute_5(host, frame, arrived)),
        6 => Box::pin(execute_6(host, frame, arrived)),
        7 => Box::pin(execute_7(host, frame, arrived)),
        8 => Box::pin(execute_8(host, frame, arrived)),
        9 => Box::pin(execute_9(host, frame, arrived)),
        11 => Box::pin(execute_11(host, frame)),
        12 => Box::pin(execute_12(host, frame)),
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
                    (
                        Some(c.engine.model_selection),
                        Some(c.engine.runtime_mode),
                        Some(c.engine.cwd),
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
            parent,
            run_id,
            title,
            worktree,
            ..
        } => super::fork::coordinator::fork_thread(
            host,
            client_request_id,
            thread_id,
            parent,
            run_id,
            title,
            worktree,
        )
        .await
        .map(|id| thread_value(&id)),
        // Lane P3-F: a Files tab save, on a blocking thread. Only into a workspace a thread here
        // uses (v1 `knownWorkspaces.assertContains`, KnownWorkspaces.ts: a project, a managed
        // worktree or a thread's worktree; GOAT 2 has no project registry yet, so a thread's root or
        // worktree).
        Command::WorkspaceWriteFile {
            cwd,
            relative_path,
            contents,
            expected_version,
            text_format,
            ..
        } => {
            // Every thread's workspace root and worktree; a plain working folder only for a thread a
            // person started (a bot runs from the host's default folder, often home, and a worker's
            // folder is an agent's choice: neither may open that folder to saves).
            let known: Vec<std::path::PathBuf> = store
                .cards()
                .into_iter()
                .flat_map(|card| {
                    let person = card.kind == goat2_contracts::ThreadKind::User;
                    let workspace = card
                        .workspace
                        .map(|w| std::iter::once(w.root).chain(w.worktree_path));
                    person
                        .then_some(card.engine.cwd)
                        .into_iter()
                        .chain(workspace.into_iter().flatten())
                })
                .filter(|path| !path.is_empty())
                .map(std::path::PathBuf::from)
                .collect();
            let written = tokio::task::spawn_blocking(move || {
                if !crate::files::file_io::known_workspace(cwd.as_str(), &known) {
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
        Command::StartThread {
            machine: Some(_), ..
        } => Err(Refused::passing(
            Reason::NotAvailable,
            "remote machines are not available yet",
        )),
        Command::StartThread {
            client_request_id,
            kind,
            title,
            bot_id,
            parent,
            side_chat_of,
            model_selection,
            runtime_mode,
            cwd,
            text,
            workspace_strategy,
            project_id,
            attachments,
            ..
        } => {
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
                        |card| card.engine.cwd.clone(),
                    )
                });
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
            let new_thread = NewThread {
                kind,
                title,
                bot_id,
                parent: parent_ref.clone(),
                launched_by: None,
                side_chat_of,
                engine,
                project_id: project.as_ref().map(|(_, p)| p.id.clone()),
            };
            // In a project, created while the project is live, so it cannot interleave with that
            // project's delete (projects/service.rs while_live).
            let card = match &project {
                None => create_thread(host, None, new_thread).map_err(store_error)?,
                Some((projects, p)) => projects
                    .while_live(&p.id, |_| create_thread(host, None, new_thread))
                    .map_err(|e| Refused::from(crate::projects::frames::project_error(e)))?
                    .map_err(store_error)?,
            };
            // P5-W: the workspace is recorded before the first input, so the actor prepares it
            // before its first run.
            if let Some(strategy) = workspace_strategy {
                crate::worktree::wiring::record_workspace(host, &card, strategy)
                    .map_err(store_error)?;
            }
            if let Some(parent) = &parent_ref {
                record_child_started(host, parent, &card.id, text.clone().unwrap_or_default())?;
            }
            // A first message is its text, its attachments or both.
            let text = match text {
                Some(text) if !text.trim().is_empty() || !attachments.is_empty() => Some(text),
                None if !attachments.is_empty() => Some(String::new()),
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
                        mode: None,
                        client_request_id,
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
        // P5-W A2b: one cleanup run now (v1 runNow); the report is the answer and is published.
        Command::RunStorageCleanup { .. } => {
            match Box::pin(crate::worktree::cleanup_run::run(
                host,
                goat2_contracts::storage_cleanup::StorageCleanupTrigger::Manual,
            ))
            .await
            {
                Ok(report) => Ok(CommandValue {
                    storage_cleanup_report: Some(report),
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
            ..
        } => {
            match Box::pin(crate::worktree::cleanup_run::respond_and_publish(
                host,
                preview_id.0.clone(),
                response,
            ))
            .await
            {
                Ok(report) => Ok(CommandValue {
                    storage_cleanup_report: report,
                    ..CommandValue::default()
                }),
                Err(e) => Err(Refused::passing(Reason::Internal, e)),
            }
        }
        Command::GetThreadWorkspaceStatus { thread_id, .. } => {
            let status =
                crate::worktree::restore::get_thread_workspace_status(host, &thread_id).await;
            Ok(CommandValue {
                thread_workspace_status: Some(status),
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

            let cwd = card.engine.cwd.clone();
            let canonical_cwd =
                std::fs::canonicalize(&cwd).unwrap_or_else(|_| std::path::PathBuf::from(&cwd));
            let check_idle = || -> Result<(), RestoreCheckpointError> {
                let Some(fresh) = host.inner.store.card(&thread_id) else {
                    return Err(RestoreCheckpointError::Busy(
                        "Thread is no longer available.".into(),
                    ));
                };
                if crate::worktree::restore::card_is_busy(host, &fresh) {
                    return Err(RestoreCheckpointError::Busy(
                        "Interrupt the current turn before reverting checkpoints.".into(),
                    ));
                }
                if restore_files
                    && !cwd.trim().is_empty()
                    && host.inner.store.cards().into_iter().any(|other| {
                        other.id != thread_id
                            && crate::worktree::restore::card_is_busy(host, &other)
                            && !other.engine.cwd.trim().is_empty()
                            && std::fs::canonicalize(&other.engine.cwd)
                                .unwrap_or_else(|_| std::path::PathBuf::from(&other.engine.cwd))
                                == canonical_cwd
                    })
                {
                    return Err(RestoreCheckpointError::Busy(
                        "Another active thread is using this workspace folder.".into(),
                    ));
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
                    "This thread has no workspace directory.",
                ));
            }

            let restored = if is_undo {
                host.inner
                    .checkpoints
                    .undo_restore_checked(&thread_id, &cwd, check_idle)
                    .await
            } else {
                host.inner
                    .checkpoints
                    .restore_checkpoint_checked(
                        &thread_id,
                        &cwd,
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
        Command::RemoveWorktree {
            client_request_id,
            path,
            thread_id,
            force,
            delete_branch,
            delete_unsaved_branch,
            ..
        } => {
            use crate::worktree::remove_host::{
                RemoveRefusal, RemoveRequest, host_remove_worktree_keyed,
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
            match Box::pin(host_remove_worktree_keyed(
                host,
                &client_request_id,
                &args,
                &request,
            ))
            .await
            {
                Ok(removal) => Ok(CommandValue {
                    worktree_removal: Some(Box::new(removal)),
                    ..CommandValue::default()
                }),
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
                Err(RemoveRefusal::NotAWorktree(m)) => {
                    Err(refuse(Code::NotFound, "not_a_worktree", m))
                }
                Err(RemoveRefusal::Unavailable(m)) => {
                    Err(Refused::passing(Reason::NotAvailable, m))
                }
                // A GOAT 2 reason (v1 branchBlocker's default-branch refusal), passing.
                Err(RemoveRefusal::DefaultBranch(m)) => {
                    Err(refuse(Code::FailedPrecondition, "default_branch", m))
                }
                Err(RemoveRefusal::Unknown(m)) => {
                    Err(command_error(Reason::UnknownOutcome, m).into())
                }
            }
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
        // C5-38: answered above where crate::cua::status serves it (macOS); elsewhere it passes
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
        Command::CreatePhoneInvite { .. } | Command::CancelPhoneInvite { .. } => {
            Err(Refused::passing(
                Reason::NotAvailable,
                "phones are not available on this host",
            ))
        }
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
            ..
        } => {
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
                client_request_id,
                None,
            )
            .await
        }
        Command::StopThread { thread_id, .. } => {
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

#[allow(unused_variables)]
async fn execute_4(host: &Host, frame: Command, arrived: tokio::time::Instant) -> Executed {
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
            host.delete_thread(&thread_id).await?;
            Ok(thread_value(&thread_id))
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
            follow_up_mode,
            ..
        } => {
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
                    change(
                        host,
                        &thread_id,
                        ThreadChanged {
                            runtime_mode,
                            follow_up_mode,
                            ..Default::default()
                        },
                    )?;
                }
                if let Some(selection) = applied {
                    crate::bot::registry::update_bot(host, &bot.bot_id, |b| {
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
                let selection = selection.clone();
                ask(host, &thread_id, |reply| Msg::SwitchProvider {
                    selection: selection.clone(),
                    defer_if_busy: false,
                    runtime_mode,
                    follow_up_mode,
                    reply,
                })
                .await?;
                return Ok(thread_value(&thread_id));
            }
            let provider_instance_id = match &model_selection {
                Some(selection) => provider_change(host, &thread_id, selection)?,
                None => None,
            };
            let moving = provider_instance_id
                .is_some()
                .then(|| model_selection.clone())
                .flatten();
            let reply = change(
                host,
                &thread_id,
                ThreadChanged {
                    model_selection: model_selection.clone(),
                    provider_instance_id,
                    runtime_mode,
                    follow_up_mode,
                    ..Default::default()
                },
            );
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
            // The bot settings model picker changes the bot's own thread (provider wire, lane
            // P2-M): the profile's default model follows it.
            if let (Some(selection), Some(bot)) = (
                model_selection,
                crate::bot::registry::bot_of_thread(host, &thread_id),
            ) {
                crate::bot::registry::update_bot(host, &bot.bot_id, |b| {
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
                crate::bot::models::sanitize_selection_options(host, &model_selection, false);
            let profile = crate::bot::registry::create_bot(
                host,
                name,
                purpose,
                face,
                model_selection,
                BotRole::Member,
            )
            .map_err(store_error)?;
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
            ..
        } => crate::bot::commands::update_bot(
            host,
            &bot_id,
            crate::bot::commands::BotChange {
                name,
                purpose,
                face,
                default_model_selection,
                instructions,
            },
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
        Command::ListBotNotes { bot_id, .. } => crate::bot::commands::list_bot_notes(host, &bot_id)
            .await
            .map_err(Refused::from),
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
async fn execute_8(host: &Host, frame: Command, arrived: tokio::time::Instant) -> Executed {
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
        Command::RetryThread { thread_id, .. } => {
            ask(host, &thread_id, Msg::RetryPreparation).await?;
            Ok(thread_value(&thread_id))
        }
        Command::ChangeThreadWorkspace { .. } | Command::HandoffWorktree { .. } => {
            Err(Refused::passing(
                Reason::NotAvailable,
                "this command is not available in this host build yet",
            ))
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
        // docs/structure/71 I-2: absent fields stay; the change is saved before it is published to
        // subscribe_settings, which carries the new value (the answer has none).
        Command::UpdateSettings {
            goat_bot_alerts,
            new_worktrees_start_from_origin,
            text_generation_model_selection,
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
            keep_awake_while_agents_work,
            computer_use_enabled,
            show_agent_cursor,
            cursor_name_label,
            cursor_window_border,
            memory_enabled,
            memory_sync_enabled,
            ..
        } => {
            let mut next_memory_flags = None;
            host.inner
                .settings
                .update(|s| {
                    if let Some(mode) = goat_bot_alerts {
                        s.goat_bot_alerts = mode.into();
                    }
                    if let Some(on) = new_worktrees_start_from_origin {
                        s.new_worktrees_start_from_origin = on;
                    }
                    if let Some(selection) = text_generation_model_selection {
                        s.text_generation_model_selection = selection;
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
                    // C5-35: a person's setting; this UI-socket frame is the only way to change it.
                    if let Some(on) = keep_awake_while_agents_work {
                        s.keep_awake_while_agents_work = on;
                    }
                    // Computer Use master toggle (default true; persisted in settings.json).
                    if let Some(on) = computer_use_enabled {
                        s.computer_use_enabled = on;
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
                    next_memory_flags = Some((s.memory_enabled, s.memory_sync_enabled));
                })
                .map_err(|why| command_error(Reason::NotAllowed, why))?;
            if let Some((mem_on, sync_on)) = next_memory_flags {
                host.inner.memory.update_settings(mem_on, sync_on);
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
                    (!card.engine.cwd.is_empty()).then(|| std::path::PathBuf::from(card.engine.cwd))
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
            ..
        } => {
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
            let input = crate::forge::git_actions::StackedActionInput {
                cwd: cwd_path,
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
            match host.inner.forge.git_run_action(input, thread_id).await {
                Ok(result) => Ok(CommandValue {
                    git_action: Some(result),
                    ..Default::default()
                }),
                Err(err) => {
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
        Command::GitCreateBranch {
            cwd,
            branch,
            start_point,
            checkout,
            thread_id,
            ..
        } => {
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
                cwd: cwd_path,
                branch,
                start_point,
                checkout: checkout.unwrap_or(true),
            };
            match host.inner.forge.git_create_branch(input).await {
                Ok(result) => Ok(CommandValue {
                    git_create_branch: Some(result),
                    ..Default::default()
                }),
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
        Command::GitCheckoutBranch {
            cwd,
            branch,
            thread_id,
            ..
        } => {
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
                cwd: cwd_path,
                branch,
            };
            match host.inner.forge.git_checkout_branch(input).await {
                Ok(result) => Ok(CommandValue {
                    git_checkout_branch: Some(result),
                    ..Default::default()
                }),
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
        Command::GitDeleteBranch {
            cwd,
            branch,
            force,
            thread_id,
            ..
        } => {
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
        Command::McpAppRequest {
            thread_id,
            item_id,
            request,
            ..
        } => Box::pin(execute_mcp_app_request(host, thread_id, item_id, request)).await,
        _ => Err(command_error(Reason::InvalidRequest, "not a command frame").into()),
    }
}

/// Maximum size (16 KiB) of rendered MCP App model context text (GOAT 1 parity).
const MCP_APP_MODEL_CONTEXT_MAX_BYTES: usize = 16 * 1024;
const MCP_APP_MODEL_CONTEXT_MAX_ENTRIES_PER_CONVERSATION: i64 = 32;
const MCP_APP_MODEL_CONTEXT_DB: &str = "mcp-app-context.sqlite";
const MCP_APP_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

fn open_mcp_app_context_db(data_dir: &std::path::Path) -> Result<rusqlite::Connection, String> {
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let path = data_dir.join(MCP_APP_MODEL_CONTEXT_DB);
    let conn = rusqlite::Connection::open(&path).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE IF NOT EXISTS mcp_app_model_contexts (
             conversation_thread_id TEXT NOT NULL,
             source_thread_id TEXT NOT NULL,
             item_id TEXT NOT NULL,
             server TEXT NOT NULL,
             tool TEXT NOT NULL,
             text TEXT NOT NULL,
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (conversation_thread_id, source_thread_id, item_id)
         );
         CREATE INDEX IF NOT EXISTS idx_mcp_app_ctx_conv
             ON mcp_app_model_contexts (conversation_thread_id, updated_at);",
    )
    .map_err(|e| e.to_string())?;
    Ok(conn)
}

fn upsert_mcp_app_model_context_blocking(
    data_dir: &std::path::Path,
    conversation_thread_id: &ThreadId,
    source_thread_id: &ThreadId,
    item_id: &ItemId,
    server: &str,
    tool: &str,
    rendered_text: Option<&str>,
) -> Result<(), String> {
    let db_path = data_dir.join(MCP_APP_MODEL_CONTEXT_DB);
    if rendered_text.is_none() && !db_path.exists() {
        return Ok(());
    }
    let conn = open_mcp_app_context_db(data_dir)?;
    match rendered_text {
        None => {
            conn.execute(
                "DELETE FROM mcp_app_model_contexts
                 WHERE conversation_thread_id = ?1
                   AND source_thread_id = ?2
                   AND item_id = ?3",
                rusqlite::params![
                    conversation_thread_id.as_str(),
                    source_thread_id.as_str(),
                    item_id.as_str(),
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        Some(text) => {
            let now_ms = chrono::Utc::now().timestamp_millis();
            conn.execute(
                "INSERT INTO mcp_app_model_contexts (
                     conversation_thread_id, source_thread_id, item_id, server, tool, text, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(conversation_thread_id, source_thread_id, item_id)
                 DO UPDATE SET server = excluded.server,
                               tool = excluded.tool,
                               text = excluded.text,
                               updated_at = excluded.updated_at",
                rusqlite::params![
                    conversation_thread_id.as_str(),
                    source_thread_id.as_str(),
                    item_id.as_str(),
                    server,
                    tool,
                    text,
                    now_ms,
                ],
            )
            .map_err(|e| e.to_string())?;
            conn.execute(
                "DELETE FROM mcp_app_model_contexts
                 WHERE conversation_thread_id = ?1
                   AND rowid NOT IN (
                       SELECT rowid FROM mcp_app_model_contexts
                       WHERE conversation_thread_id = ?1
                       ORDER BY updated_at DESC, rowid DESC
                       LIMIT ?2
                   )",
                rusqlite::params![
                    conversation_thread_id.as_str(),
                    MCP_APP_MODEL_CONTEXT_MAX_ENTRIES_PER_CONVERSATION,
                ],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Reads persisted MCP App model contexts for `conversation_thread_id` and formats a bounded
/// `<mcp_app_model_context>` block (capped at 16 KiB) for provider turn/steer delivery.
pub(crate) fn mcp_app_model_context_for_provider(
    data_dir: &std::path::Path,
    conversation_thread_id: &ThreadId,
) -> Option<String> {
    let db_path = data_dir.join(MCP_APP_MODEL_CONTEXT_DB);
    if !db_path.exists() {
        return None;
    }
    let conn = open_mcp_app_context_db(data_dir).ok()?;
    let mut stmt = conn
        .prepare(
            "SELECT server, tool, item_id, text
             FROM mcp_app_model_contexts
             WHERE conversation_thread_id = ?1
             ORDER BY updated_at DESC, rowid DESC",
        )
        .ok()?;
    let rows = stmt
        .query_map(rusqlite::params![conversation_thread_id.as_str()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .ok()?;

    const OMITTED_PREFIX: &str = "[older MCP app context omitted]\n\n";
    const TRUNCATED_SUFFIX: &str = "\n...[truncated]";
    let max_body_with_prefix = MCP_APP_MODEL_CONTEXT_MAX_BYTES.saturating_sub(OMITTED_PREFIX.len());
    let mut kept_newest_first: Vec<String> = Vec::new();
    let mut used_bytes = 0usize;
    let mut omitted_older = false;

    for row in rows.flatten() {
        let (server, tool, item_id, text) = row;
        if text.trim().is_empty() {
            continue;
        }
        let section = format!("[MCP App: {server}/{tool} (item {item_id})]\n{text}");
        if kept_newest_first.is_empty() {
            if section.len() <= MCP_APP_MODEL_CONTEXT_MAX_BYTES {
                used_bytes = section.len();
                kept_newest_first.push(section);
            } else {
                let mut end =
                    MCP_APP_MODEL_CONTEXT_MAX_BYTES.saturating_sub(TRUNCATED_SUFFIX.len());
                while end > 0 && !section.is_char_boundary(end) {
                    end -= 1;
                }
                let mut clipped = section[..end].to_owned();
                clipped.push_str(TRUNCATED_SUFFIX);
                used_bytes = clipped.len();
                kept_newest_first.push(clipped);
            }
            continue;
        }
        let next_bytes = used_bytes.saturating_add(2).saturating_add(section.len());
        if next_bytes <= max_body_with_prefix {
            used_bytes = next_bytes;
            kept_newest_first.push(section);
        } else {
            omitted_older = true;
            break;
        }
    }
    if kept_newest_first.is_empty() {
        return None;
    }
    kept_newest_first.reverse();
    let mut body = kept_newest_first.join("\n\n");
    if omitted_older {
        body = format!("{OMITTED_PREFIX}{body}");
    }
    Some(format!(
        "<mcp_app_model_context>\n{body}\n</mcp_app_model_context>"
    ))
}

/// Prepends persisted MCP App model context to the first engine input of a turn or steer.
pub(crate) fn prepend_mcp_app_model_context(
    context_block: &str,
    inputs: &mut [crate::engine::EngineInput],
) {
    if context_block.is_empty() {
        return;
    }
    if let Some(first) = inputs.first_mut() {
        if first.text.is_empty() {
            first.text = context_block.to_owned();
        } else {
            first.text = format!("{context_block}\n\n{}", first.text);
        }
    }
}

/// Returns `true` when `conversation_thread_id` is `source_thread_id` itself or descends from it
/// through fork lineage (`ThreadCard::forked_from`).
fn is_in_fork_lineage(
    store: &Arc<dyn ThreadStore>,
    conversation_thread_id: &ThreadId,
    source_thread_id: &ThreadId,
) -> bool {
    if conversation_thread_id == source_thread_id {
        return true;
    }
    let mut visited = std::collections::HashSet::new();
    let mut current = conversation_thread_id.clone();
    for _ in 0..64 {
        if !visited.insert(current.clone()) {
            break;
        }
        let Some(card) = store.card(&current) else {
            break;
        };
        let Some(forked) = card.forked_from else {
            break;
        };
        if forked.thread_id == *source_thread_id {
            return true;
        }
        current = forked.thread_id;
    }
    false
}

fn mcp_app_refusal(
    reason: goat2_contracts::McpAppRequestErrorReason,
    message: impl Into<String>,
) -> Refused {
    use goat2_contracts::{AgentSurfaceErrorCode, McpAppRequestErrorReason};
    let code = match &reason {
        McpAppRequestErrorReason::NotAnApp
        | McpAppRequestErrorReason::ProviderUnsupported
        | McpAppRequestErrorReason::SessionStopped => AgentSurfaceErrorCode::FailedPrecondition,
        McpAppRequestErrorReason::ToolNotCallable => AgentSurfaceErrorCode::PermissionDenied,
        McpAppRequestErrorReason::UnsupportedContent => AgentSurfaceErrorCode::InvalidRequest,
        McpAppRequestErrorReason::RequestFailed | McpAppRequestErrorReason::Unknown(_) => {
            AgentSurfaceErrorCode::Internal
        }
    };
    Refused::passing_error(CommandError {
        code,
        reason: reason.as_str().to_owned(),
        message: message.into(),
        retryable: false,
        details: None,
    })
}

fn extract_mcp_app_from_value(value: &Value) -> Option<goat2_contracts::McpAppReference> {
    let obj = value.as_object()?;
    let raw = obj
        .get(goat2_contracts::tool_output::MCP_APP_OUTPUT_KEY)
        .or_else(|| obj.get("t3McpApp"))?;
    serde_json::from_value(raw.clone()).ok()
}

fn find_mcp_app_reference_blocking(
    store: &Arc<dyn ThreadStore>,
    thread_id: &ThreadId,
    item_id: &ItemId,
) -> Result<Option<goat2_contracts::McpAppReference>, Box<Refused>> {
    let Some(head) = store.last_seq(thread_id) else {
        return Err(Box::new(Refused::passing(
            Reason::ThreadNotFound,
            "thread not found",
        )));
    };
    let mut before = head.saturating_add(1);
    let completed = loop {
        let (lines, more, first) = store
            .read_page_cursor(thread_id, before, 200)
            .map_err(|e| Box::new(Refused::from(store_error(e))))?;
        if let Some(found) = lines.into_iter().rev().find_map(|line| match line.event {
            LogEvent::ItemCompleted(item) if item.item.id == *item_id => Some(*item),
            _ => None,
        }) {
            break Some(found);
        }
        if !more {
            break None;
        }
        before = first.filter(|seq| *seq < before).ok_or_else(|| {
            Box::new(Refused::from(command_error(
                Reason::Internal,
                "thread history page did not advance",
            )))
        })?;
    };
    let Some(completed) = completed else {
        return Ok(None);
    };
    let TurnItemBody::DynamicTool {
        output_meta,
        output,
        ..
    } = completed.item.body
    else {
        return Ok(None);
    };
    if let Some(app) = output_meta.and_then(|meta| meta.mcp_app) {
        return Ok(Some(app));
    }
    if let Some(value) = output
        && let Some(app) = extract_mcp_app_from_value(&value)
    {
        return Ok(Some(app));
    }
    if let Some(blob) = completed.blob
        && let Ok(bytes) = store.read_blob(thread_id, &blob)
        && let Ok(value) = serde_json::from_slice::<Value>(&bytes)
        && let Some(app) = extract_mcp_app_from_value(&value)
    {
        return Ok(Some(app));
    }
    Ok(None)
}

#[allow(clippy::result_large_err)]
fn render_mcp_app_model_context(
    content: Option<&Vec<Value>>,
    structured_content: Option<&serde_json::Map<String, Value>>,
) -> Result<Option<String>, Refused> {
    use goat2_contracts::McpAppRequestErrorReason;
    let mut parts: Vec<String> = Vec::new();
    if let Some(blocks) = content {
        for block in blocks {
            let Some(obj) = block.as_object() else {
                return Err(mcp_app_refusal(
                    McpAppRequestErrorReason::UnsupportedContent,
                    "Only text and structured content are supported.",
                ));
            };
            let is_text = obj.get("type").and_then(Value::as_str) == Some("text")
                && obj.get("text").and_then(Value::as_str).is_some();
            if !is_text {
                return Err(mcp_app_refusal(
                    McpAppRequestErrorReason::UnsupportedContent,
                    "Only text and structured content are supported.",
                ));
            }
            if let Some(text) = obj.get("text").and_then(Value::as_str) {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    parts.push(trimmed.to_owned());
                }
            }
        }
    }
    if let Some(structured) = structured_content
        && !structured.is_empty()
    {
        let json_text = serde_json::to_string_pretty(structured).map_err(|_| {
            mcp_app_refusal(
                McpAppRequestErrorReason::RequestFailed,
                "Failed to serialize structured model context.",
            )
        })?;
        parts.push(format!("Structured context:\n{json_text}"));
    }
    if parts.is_empty() {
        return Ok(None);
    }
    let rendered = parts.join("\n\n");
    if rendered.len() > MCP_APP_MODEL_CONTEXT_MAX_BYTES {
        return Err(mcp_app_refusal(
            McpAppRequestErrorReason::RequestFailed,
            "Model context exceeds the 16 KiB limit.",
        ));
    }
    Ok(Some(rendered))
}

fn mcp_app_tool_info_from_json(tool: &Value) -> goat2_contracts::McpAppToolInfo {
    let visibility = tool
        .get("_meta")
        .and_then(|m| m.get("ui"))
        .and_then(|u| u.get("visibility"))
        .and_then(Value::as_array);
    let callable = match visibility {
        Some(entries) => entries.iter().any(|v| v.as_str() == Some("app")),
        None => true,
    };
    let read_only = tool
        .get("annotations")
        .and_then(|a| a.get("readOnlyHint"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let title = tool
        .get("title")
        .and_then(Value::as_str)
        .or_else(|| {
            tool.get("annotations")
                .and_then(|a| a.get("title"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    goat2_contracts::McpAppToolInfo {
        callable,
        read_only,
        title,
        tool: Some(tool.clone()),
    }
}

fn scrub_mcp_app_json(
    approval_values: &crate::secrets::approval_values::ApprovalValues,
    value: &mut Value,
) {
    match value {
        Value::String(s) => {
            let redacted = approval_values.redact(s);
            if redacted != *s {
                *s = redacted;
            }
        }
        Value::Array(items) => {
            for item in items {
                scrub_mcp_app_json(approval_values, item);
            }
        }
        Value::Object(map) => {
            for entry in map.values_mut() {
                scrub_mcp_app_json(approval_values, entry);
            }
        }
        _ => {}
    }
}

enum McpAppServerOp {
    ToolInfo {
        name: String,
    },
    CallTool {
        name: String,
        arguments: serde_json::Map<String, Value>,
    },
    ReadResource {
        uri: String,
    },
}

enum McpAppServerAnswer {
    ToolInfo(goat2_contracts::McpAppToolInfo),
    CallTool(goat2_contracts::McpAppCallToolResult),
    ReadResource(goat2_contracts::McpAppReadResourceResult),
}

async fn run_mcp_app_stdio_op(
    command: &str,
    args: &[String],
    env: &std::collections::BTreeMap<String, String>,
    cwd: Option<&std::path::Path>,
    op: McpAppServerOp,
) -> Result<McpAppServerAnswer, Refused> {
    use goat2_contracts::{
        McpAppCallToolResult, McpAppReadResourceResult, McpAppRequestErrorReason, McpAppToolInfo,
    };
    use rmcp::ServiceExt as _;
    use rmcp::model::{CallToolRequestParams, ReadResourceRequestParams};
    use rmcp::transport::TokioChildProcess;

    let mut cmd = tokio::process::Command::new(command);
    cmd.args(args).envs(env).kill_on_drop(true);
    if let Some(dir) = cwd
        && dir.is_dir()
    {
        cmd.current_dir(dir);
    }
    let (transport, _stderr) = TokioChildProcess::builder(cmd)
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| {
            mcp_app_refusal(
                McpAppRequestErrorReason::RequestFailed,
                "The app's MCP server request failed.",
            )
        })?;
    let client = tokio::time::timeout(MCP_APP_REQUEST_TIMEOUT, ().serve(transport))
        .await
        .map_err(|_| {
            mcp_app_refusal(
                McpAppRequestErrorReason::RequestFailed,
                "The app's MCP server request timed out.",
            )
        })?
        .map_err(|_| {
            mcp_app_refusal(
                McpAppRequestErrorReason::RequestFailed,
                "The app's MCP server request failed.",
            )
        })?;

    let outcome = match op {
        McpAppServerOp::ToolInfo { name } => {
            let tools = tokio::time::timeout(MCP_APP_REQUEST_TIMEOUT, client.list_all_tools())
                .await
                .map_err(|_| {
                    mcp_app_refusal(
                        McpAppRequestErrorReason::RequestFailed,
                        "The app's MCP server request timed out.",
                    )
                })?
                .map_err(|_| {
                    mcp_app_refusal(
                        McpAppRequestErrorReason::RequestFailed,
                        "The app's MCP server request failed.",
                    )
                })?;
            let found = tools.into_iter().find(|t| t.name.as_ref() == name);
            let info = match found {
                Some(tool) => {
                    let tool_json = serde_json::to_value(&tool).unwrap_or(Value::Null);
                    mcp_app_tool_info_from_json(&tool_json)
                }
                None => McpAppToolInfo {
                    callable: false,
                    read_only: false,
                    title: None,
                    tool: None,
                },
            };
            Ok(McpAppServerAnswer::ToolInfo(info))
        }
        McpAppServerOp::CallTool { name, arguments } => {
            let tools = tokio::time::timeout(MCP_APP_REQUEST_TIMEOUT, client.list_all_tools())
                .await
                .map_err(|_| {
                    mcp_app_refusal(
                        McpAppRequestErrorReason::RequestFailed,
                        "The app's MCP server request timed out.",
                    )
                })?
                .map_err(|_| {
                    mcp_app_refusal(
                        McpAppRequestErrorReason::RequestFailed,
                        "The app's MCP server request failed.",
                    )
                })?;
            let info = tools
                .into_iter()
                .find(|t| t.name.as_ref() == name)
                .map(|t| {
                    let tool_json = serde_json::to_value(&t).unwrap_or(Value::Null);
                    mcp_app_tool_info_from_json(&tool_json)
                });
            if !info.is_some_and(|i| i.callable) {
                Err(mcp_app_refusal(
                    McpAppRequestErrorReason::ToolNotCallable,
                    "This app cannot call that tool.",
                ))
            } else {
                let params = CallToolRequestParams::new(name).with_arguments(arguments);
                let result =
                    tokio::time::timeout(MCP_APP_REQUEST_TIMEOUT, client.call_tool(params))
                        .await
                        .map_err(|_| {
                            mcp_app_refusal(
                                McpAppRequestErrorReason::RequestFailed,
                                "The app's MCP server request timed out.",
                            )
                        })?
                        .map_err(|_| {
                            mcp_app_refusal(
                                McpAppRequestErrorReason::RequestFailed,
                                "The app's MCP server request failed.",
                            )
                        })?;
                let content = result
                    .content
                    .into_iter()
                    .filter_map(|c| serde_json::to_value(c).ok())
                    .collect();
                let meta = result.meta.and_then(|m| serde_json::to_value(m).ok());
                Ok(McpAppServerAnswer::CallTool(McpAppCallToolResult {
                    content,
                    structured_content: result.structured_content,
                    is_error: result.is_error,
                    meta,
                }))
            }
        }
        McpAppServerOp::ReadResource { uri } => {
            let params = ReadResourceRequestParams::new(uri);
            let result =
                tokio::time::timeout(MCP_APP_REQUEST_TIMEOUT, client.read_resource(params))
                    .await
                    .map_err(|_| {
                        mcp_app_refusal(
                            McpAppRequestErrorReason::RequestFailed,
                            "The app's MCP server request timed out.",
                        )
                    })?
                    .map_err(|_| {
                        mcp_app_refusal(
                            McpAppRequestErrorReason::RequestFailed,
                            "The app's MCP server request failed.",
                        )
                    })?;
            let contents = result
                .contents
                .into_iter()
                .filter_map(|c| serde_json::to_value(c).ok())
                .collect();
            Ok(McpAppServerAnswer::ReadResource(McpAppReadResourceResult {
                contents,
            }))
        }
    };
    let _ = client.cancel().await;
    outcome
}

async fn post_http_mcp_jsonrpc(
    url: &url::Url,
    headers: &std::collections::BTreeMap<String, String>,
    session_id: Option<&str>,
    body: &Value,
) -> Result<(Option<String>, Option<Value>), Refused> {
    use goat2_contracts::McpAppRequestErrorReason;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let fail = |msg: &str| mcp_app_refusal(McpAppRequestErrorReason::RequestFailed, msg);
    if url.scheme() != "http" {
        return Err(fail(
            "HTTPS external MCP app requests are not supported by the direct host client.",
        ));
    }
    let host = url
        .host_str()
        .ok_or_else(|| fail("Invalid MCP server URL."))?;
    let port = url.port_or_known_default().unwrap_or(80);
    let connect_host = if host.starts_with('[') && host.ends_with(']') {
        &host[1..host.len() - 1]
    } else {
        host
    };
    let mut stream = tokio::time::timeout(
        MCP_APP_REQUEST_TIMEOUT,
        tokio::net::TcpStream::connect((connect_host, port)),
    )
    .await
    .map_err(|_| fail("The app's MCP server request timed out."))?
    .map_err(|_| fail("The app's MCP server request failed."))?;

    let payload = serde_json::to_vec(body).map_err(|_| fail("Failed to encode MCP request."))?;
    let base_path = if url.path().is_empty() {
        "/"
    } else {
        url.path()
    };
    let target_path = match url.query() {
        Some(q) => format!("{base_path}?{q}"),
        None => base_path.to_owned(),
    };
    let host_header = match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_owned(),
    };
    let mut req = format!(
        "POST {target_path} HTTP/1.1\r\nHost: {host_header}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n",
        payload.len()
    );
    if let Some(sid) = session_id {
        if sid.contains('\r') || sid.contains('\n') {
            return Err(fail("Invalid MCP session header."));
        }
        req.push_str(&format!("Mcp-Session-Id: {sid}\r\n"));
    }
    for (k, v) in headers {
        if k.contains('\r') || k.contains('\n') || v.contains('\r') || v.contains('\n') {
            return Err(fail("Invalid MCP request header."));
        }
        if !k.eq_ignore_ascii_case("host")
            && !k.eq_ignore_ascii_case("content-length")
            && !k.eq_ignore_ascii_case("connection")
            && !k.eq_ignore_ascii_case("content-type")
            && !k.eq_ignore_ascii_case("accept")
        {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    req.push_str("\r\n");

    let raw = tokio::time::timeout(MCP_APP_REQUEST_TIMEOUT, async {
        stream.write_all(req.as_bytes()).await?;
        stream.write_all(&payload).await?;
        stream.flush().await?;
        let mut raw = Vec::new();
        let mut buf = [0u8; 8192];
        const MAX_HTTP_BYTES: usize = 2 * 1024 * 1024;
        loop {
            let n = stream.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            if raw.len().saturating_add(n) > MAX_HTTP_BYTES {
                return Err(std::io::Error::other("response too large"));
            }
            raw.extend_from_slice(&buf[..n]);
        }
        Ok::<Vec<u8>, std::io::Error>(raw)
    })
    .await
    .map_err(|_| fail("The app's MCP server request timed out."))?
    .map_err(|_| fail("The app's MCP server request failed."))?;

    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| fail("Invalid HTTP response from MCP server."))?;
    let head = std::str::from_utf8(&raw[..split])
        .map_err(|_| fail("Invalid HTTP headers from MCP server."))?;
    let mut lines = head.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| fail("Missing HTTP status line from MCP server."))?;
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| fail("Invalid HTTP status from MCP server."))?;
    let mut chunked = false;
    let mut content_type = String::new();
    let mut next_session_id: Option<String> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            } else if key.eq_ignore_ascii_case("content-type") {
                content_type = val.to_ascii_lowercase();
            } else if key.eq_ignore_ascii_case("mcp-session-id") && !val.is_empty() {
                next_session_id = Some(val.to_owned());
            }
        }
    }
    if !(200..300).contains(&status_code) {
        return Err(fail("The app's MCP server request failed."));
    }
    let body_raw = &raw[split + 4..];
    let body_bytes = if chunked {
        decode_http_chunked(body_raw).ok_or_else(|| fail("Malformed chunked MCP response."))?
    } else {
        body_raw.to_vec()
    };
    if body_bytes.is_empty() || status_code == 202 || status_code == 204 {
        return Ok((next_session_id, None));
    }
    let body_text =
        std::str::from_utf8(&body_bytes).map_err(|_| fail("Invalid UTF-8 MCP response."))?;
    let expected_id = body.get("id");
    if content_type.contains("text/event-stream") {
        let mut matched: Option<Value> = None;
        let mut fallback_response: Option<Value> = None;
        let mut event_data: Vec<&str> = Vec::new();
        let mut flush_event = |data_lines: &mut Vec<&str>| {
            if data_lines.is_empty() {
                return;
            }
            let joined = data_lines.join("\n");
            data_lines.clear();
            let trimmed = joined.trim();
            if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                if let Some(exp) = expected_id {
                    if parsed.get("id") == Some(exp) {
                        matched = Some(parsed);
                    }
                } else if parsed.get("result").is_some() || parsed.get("error").is_some() {
                    fallback_response = Some(parsed);
                }
            }
        };
        for raw_line in body_text.lines() {
            let line = raw_line.trim_end_matches('\r');
            if line.is_empty() {
                flush_event(&mut event_data);
            } else if let Some(data) = line.strip_prefix("data:") {
                event_data.push(data.trim_start());
            }
        }
        flush_event(&mut event_data);
        let chosen = if expected_id.is_some() {
            matched
        } else {
            fallback_response
        };
        Ok((next_session_id, chosen))
    } else {
        let parsed: Value = serde_json::from_str(body_text)
            .map_err(|_| fail("Invalid JSON response from MCP server."))?;
        Ok((next_session_id, Some(parsed)))
    }
}

fn decode_http_chunked(mut input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let crlf = input.windows(2).position(|w| w == b"\r\n")?;
        let size_str = std::str::from_utf8(&input[..crlf]).ok()?;
        let size_hex = size_str.split(';').next()?.trim();
        let size = usize::from_str_radix(size_hex, 16).ok()?;
        input = &input[crlf + 2..];
        if size == 0 {
            return Some(out);
        }
        if input.len() < size + 2 {
            return None;
        }
        out.extend_from_slice(&input[..size]);
        input = &input[size + 2..];
    }
}

async fn list_http_mcp_tools(
    parsed_url: &url::Url,
    headers: &std::collections::BTreeMap<String, String>,
    session_id: Option<&str>,
) -> Result<Vec<Value>, Refused> {
    use goat2_contracts::McpAppRequestErrorReason;
    let fail = || {
        mcp_app_refusal(
            McpAppRequestErrorReason::RequestFailed,
            "The app's MCP server request failed.",
        )
    };
    let mut tools: Vec<Value> = Vec::new();
    let mut cursor: Option<String> = None;
    for req_id in 2u64..18 {
        let params = match &cursor {
            Some(c) => serde_json::json!({ "cursor": c }),
            None => serde_json::json!({}),
        };
        let (_, resp) = post_http_mcp_jsonrpc(
            parsed_url,
            headers,
            session_id,
            &serde_json::json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "method": "tools/list",
                "params": params
            }),
        )
        .await?;
        let resp = resp.ok_or_else(fail)?;
        if resp.get("error").is_some() {
            return Err(fail());
        }
        let result = resp.get("result").ok_or_else(fail)?;
        if let Some(arr) = result.get("tools").and_then(Value::as_array) {
            tools.extend(arr.iter().cloned());
        }
        cursor = result
            .get("nextCursor")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    Ok(tools)
}

async fn run_mcp_app_http_op(
    raw_url: &str,
    headers: &std::collections::BTreeMap<String, String>,
    op: McpAppServerOp,
) -> Result<McpAppServerAnswer, Refused> {
    use goat2_contracts::{
        McpAppCallToolResult, McpAppReadResourceResult, McpAppRequestErrorReason, McpAppToolInfo,
    };
    let fail = || {
        mcp_app_refusal(
            McpAppRequestErrorReason::RequestFailed,
            "The app's MCP server request failed.",
        )
    };
    let parsed_url = url::Url::parse(raw_url).map_err(|_| fail())?;
    let (session_id, init_resp) = post_http_mcp_jsonrpc(
        &parsed_url,
        headers,
        None,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "goat2-host", "version": "2" }
            }
        }),
    )
    .await?;
    if init_resp.as_ref().and_then(|v| v.get("error")).is_some() {
        return Err(fail());
    }
    let _ = post_http_mcp_jsonrpc(
        &parsed_url,
        headers,
        session_id.as_deref(),
        &serde_json::json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
            "params": {}
        }),
    )
    .await;

    match op {
        McpAppServerOp::ToolInfo { name } => {
            let tools = list_http_mcp_tools(&parsed_url, headers, session_id.as_deref()).await?;
            let found = tools
                .iter()
                .find(|t| t.get("name").and_then(Value::as_str) == Some(name.as_str()));
            let info = match found {
                Some(tool) => mcp_app_tool_info_from_json(tool),
                None => McpAppToolInfo {
                    callable: false,
                    read_only: false,
                    title: None,
                    tool: None,
                },
            };
            Ok(McpAppServerAnswer::ToolInfo(info))
        }
        McpAppServerOp::CallTool { name, arguments } => {
            let tools = list_http_mcp_tools(&parsed_url, headers, session_id.as_deref()).await?;
            let info = tools
                .iter()
                .find(|t| t.get("name").and_then(Value::as_str) == Some(name.as_str()))
                .map(mcp_app_tool_info_from_json);
            if !info.is_some_and(|i| i.callable) {
                return Err(mcp_app_refusal(
                    McpAppRequestErrorReason::ToolNotCallable,
                    "This app cannot call that tool.",
                ));
            }
            let (_, resp) = post_http_mcp_jsonrpc(
                &parsed_url,
                headers,
                session_id.as_deref(),
                &serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 100,
                    "method": "tools/call",
                    "params": {
                        "name": name,
                        "arguments": arguments
                    }
                }),
            )
            .await?;
            let resp = resp.ok_or_else(fail)?;
            if resp.get("error").is_some() {
                return Err(fail());
            }
            let result = resp.get("result").ok_or_else(fail)?;
            let content = result
                .get("content")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let structured_content = result.get("structuredContent").cloned();
            let is_error = result.get("isError").and_then(Value::as_bool);
            let meta = result.get("_meta").cloned();
            Ok(McpAppServerAnswer::CallTool(McpAppCallToolResult {
                content,
                structured_content,
                is_error,
                meta,
            }))
        }
        McpAppServerOp::ReadResource { uri } => {
            let (_, resp) = post_http_mcp_jsonrpc(
                &parsed_url,
                headers,
                session_id.as_deref(),
                &serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 100,
                    "method": "resources/read",
                    "params": { "uri": uri }
                }),
            )
            .await?;
            let resp = resp.ok_or_else(fail)?;
            if resp.get("error").is_some() {
                return Err(fail());
            }
            let result = resp.get("result").ok_or_else(fail)?;
            let contents = result
                .get("contents")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            Ok(McpAppServerAnswer::ReadResource(McpAppReadResourceResult {
                contents,
            }))
        }
    }
}

async fn execute_mcp_app_request(
    host: &Host,
    thread_id: ThreadId,
    item_id: ItemId,
    request: goat2_contracts::McpAppRequestBody,
) -> Executed {
    use goat2_contracts::{McpAppRequestBody, McpAppRequestErrorReason};

    // 1. Validate request-specific fields before any I/O (v1 non-blank checks).
    match &request {
        McpAppRequestBody::CallTool { name, .. } | McpAppRequestBody::ToolInfo { name } => {
            if name.trim().is_empty() {
                return Err(Refused::passing(
                    Reason::InvalidRequest,
                    "tool name must not be blank",
                ));
            }
        }
        McpAppRequestBody::ReadResource { uri } => {
            if uri.trim().is_empty() {
                return Err(Refused::passing(
                    Reason::InvalidRequest,
                    "resource uri must not be blank",
                ));
            }
        }
        McpAppRequestBody::UpdateModelContext {
            conversation_thread_id,
            ..
        } => {
            if host.inner.store.card(conversation_thread_id).is_none() {
                return Err(Refused::passing(
                    Reason::ThreadNotFound,
                    "conversation thread not found",
                ));
            }
        }
    }

    // 2. Validate thread exists and read producing item's McpAppReference.
    let card = host
        .inner
        .store
        .card(&thread_id)
        .ok_or_else(|| Refused::passing(Reason::ThreadNotFound, "thread not found"))?;
    let store = host.inner.store.clone();
    let tid = thread_id.clone();
    let iid = item_id.clone();
    let mcp_app =
        tokio::task::spawn_blocking(move || find_mcp_app_reference_blocking(&store, &tid, &iid))
            .await
            .map_err(|_| command_error(Reason::Internal, "could not inspect thread item"))?
            .map_err(|err| *err)?
            .ok_or_else(|| {
                mcp_app_refusal(
                    McpAppRequestErrorReason::NotAnApp,
                    "This tool call has no MCP app.",
                )
            })?;

    // 3. Handle UpdateModelContext: enforce fork lineage first, validate/render within 16 KiB,
    //    and persist in SQLite so provider turns and steers receive the context across restarts.
    if let McpAppRequestBody::UpdateModelContext {
        conversation_thread_id,
        content,
        structured_content,
    } = request
    {
        if !is_in_fork_lineage(&host.inner.store, &conversation_thread_id, &thread_id) {
            return Err(mcp_app_refusal(
                McpAppRequestErrorReason::NotAnApp,
                "This app does not belong to that conversation thread.",
            ));
        }
        let rendered = render_mcp_app_model_context(content.as_ref(), structured_content.as_ref())?;
        let data_dir = host.inner.opts.data_dir.clone();
        let conv_tid = conversation_thread_id;
        let src_tid = thread_id;
        let iid = item_id;
        let server = mcp_app.server;
        let tool = mcp_app.tool;
        tokio::task::spawn_blocking(move || {
            upsert_mcp_app_model_context_blocking(
                &data_dir,
                &conv_tid,
                &src_tid,
                &iid,
                &server,
                &tool,
                rendered.as_deref(),
            )
        })
        .await
        .map_err(|_| {
            mcp_app_refusal(
                McpAppRequestErrorReason::RequestFailed,
                "Failed to persist MCP app model context.",
            )
        })?
        .map_err(|_| {
            mcp_app_refusal(
                McpAppRequestErrorReason::RequestFailed,
                "Failed to persist MCP app model context.",
            )
        })?;
        return Ok(CommandValue::default());
    }

    // 4. For server requests (`call_tool`, `tool_info`, `read_resource`), enforce provider support
    //    and live thread session semantics, then route exclusively to the app's source MCP server.
    let driver_kind = host
        .inner
        .providers
        .factory_for_start(card.engine.provider_instance_id.as_str())
        .map(|(_, _, driver)| driver)
        .unwrap_or_else(|_| card.engine.provider_instance_id.as_str().to_owned());
    if crate::mcp_servers::supported_transports_for_driver_kind(&driver_kind).is_empty() {
        return Err(mcp_app_refusal(
            McpAppRequestErrorReason::ProviderUnsupported,
            "This thread's provider cannot run MCP app requests.",
        ));
    }
    let session_live = host
        .inner
        .sessions
        .lock()
        .expect("sessions")
        .contains_key(&thread_id);
    if !session_live {
        return Err(mcp_app_refusal(
            McpAppRequestErrorReason::SessionStopped,
            "The app's thread is not running. Send a message in the thread that created it to use the app again.",
        ));
    }

    let mcp_server_store = match &host.inner.mcp_servers {
        Ok(store) => store.clone(),
        Err(_) => {
            return Err(mcp_app_refusal(
                McpAppRequestErrorReason::RequestFailed,
                "The app's MCP server request failed.",
            ));
        }
    };
    let settings = host.inner.settings.get();
    let bundle = mcp_server_store
        .resolve_for_driver_kind(
            &driver_kind,
            &settings,
            Some(host.inner.secret_reader.as_ref()),
            &host.inner.approval_values,
        )
        .await;
    let _approval_guards = bundle.approval_guards;

    let server_target = mcp_app.server.trim();
    let Some(resolved) = bundle
        .servers
        .iter()
        .find(|s| s.name == server_target || s.provider_name == server_target)
    else {
        if bundle.skipped.iter().any(|skip| {
            (skip.name == server_target
                || crate::mcp_servers::goat_mcp_provider_name(&skip.name) == server_target)
                && skip.reason == crate::mcp_servers::SkipReason::UnsupportedTransport
        }) {
            return Err(mcp_app_refusal(
                McpAppRequestErrorReason::ProviderUnsupported,
                "This thread's provider cannot run MCP app requests.",
            ));
        }
        return Err(mcp_app_refusal(
            McpAppRequestErrorReason::RequestFailed,
            "The app's MCP server request failed.",
        ));
    };

    let op = match request {
        McpAppRequestBody::ToolInfo { name } => McpAppServerOp::ToolInfo {
            name: name.trim().to_owned(),
        },
        McpAppRequestBody::CallTool { name, arguments } => McpAppServerOp::CallTool {
            name: name.trim().to_owned(),
            arguments,
        },
        McpAppRequestBody::ReadResource { uri } => McpAppServerOp::ReadResource {
            uri: uri.trim().to_owned(),
        },
        McpAppRequestBody::UpdateModelContext { .. } => unreachable!(),
    };

    let cwd = (!card.engine.cwd.is_empty()).then(|| std::path::PathBuf::from(&card.engine.cwd));
    let answer = match &resolved.transport {
        goat2_engine_api::ExternalMcpTransport::Stdio { command, args, env } => {
            Box::pin(run_mcp_app_stdio_op(command, args, env, cwd.as_deref(), op)).await?
        }
        goat2_engine_api::ExternalMcpTransport::Http { url, headers } => {
            Box::pin(run_mcp_app_http_op(url, headers, op)).await?
        }
    };

    let approval_values = &host.inner.approval_values;
    match answer {
        McpAppServerAnswer::ToolInfo(mut info) => {
            if let Some(tool) = info.tool.as_mut() {
                scrub_mcp_app_json(approval_values, tool);
            }
            Ok(CommandValue {
                mcp_tool_info: Some(info),
                ..Default::default()
            })
        }
        McpAppServerAnswer::CallTool(mut result) => {
            for item in &mut result.content {
                scrub_mcp_app_json(approval_values, item);
            }
            if let Some(sc) = result.structured_content.as_mut() {
                scrub_mcp_app_json(approval_values, sc);
            }
            if let Some(meta) = result.meta.as_mut() {
                scrub_mcp_app_json(approval_values, meta);
            }
            Ok(CommandValue {
                mcp_call_tool: Some(result),
                ..Default::default()
            })
        }
        McpAppServerAnswer::ReadResource(mut result) => {
            for item in &mut result.contents {
                scrub_mcp_app_json(approval_values, item);
            }
            Ok(CommandValue {
                mcp_read_resource: Some(result),
                ..Default::default()
            })
        }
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
    let threads = HostThreads::new(host.clone());
    let answer = tokio::task::spawn_blocking(move || decoded.run(&projects, &threads))
        .await
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?
        .map_err(|e| Refused::from(*e))?;
    let mut value = CommandValue::default();
    match answer {
        FrameAnswer::Created(created) => value.project_created = Some(created),
        FrameAnswer::Project(project) => value.project = Some(project),
        FrameAnswer::Opened(opened) => value.project_opened = Some(opened),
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
        let mut before = head.saturating_add(1);
        // The store seeks backwards in <= 1 MiB pages; worst case scans this thread's entire log,
        // including sealed segments, but never reads any other thread or retains the whole log.
        let completed = loop {
            let (lines, more, first) = store
                .read_page_cursor(thread, before, 200)
                .map_err(store_error)?;
            if let Some(item) = lines.into_iter().rev().find_map(|line| match line.event {
                LogEvent::ItemCompleted(item)
                    if item.item.id == *id && run.is_none_or(|run| item.run_id == *run) =>
                {
                    Some(*item)
                }
                _ => None,
            }) {
                break item;
            }
            if !more {
                return Err(command_error(Reason::RequestNotFound, "item not found"));
            }
            before = first.filter(|seq| *seq < before).ok_or_else(|| {
                command_error(Reason::Internal, "thread history page did not advance")
            })?;
        };
        let mut item = completed.item;
        if let Some(blob) = &completed.blob {
            let mut text =
                String::from_utf8(store.read_blob(thread, blob).map_err(store_error)?)
                    .map_err(|_| command_error(Reason::Internal, "item blob is not UTF-8"))?;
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
                        command_error(Reason::Internal, "the kept tool output is not JSON")
                    })?;
                    *output = Some(value);
                    *output_omitted = None;
                }
                TurnItemBody::UserMessage { text: field, .. }
                | TurnItemBody::AssistantMessage { text: field, .. }
                | TurnItemBody::Reasoning { text: field, .. } => *field = text,
                TurnItemBody::ProposedPlan { markdown, .. } => *markdown = text,
                TurnItemBody::FileChange { diff_str, .. } => *diff_str = Some(text),
                TurnItemBody::Subagent { result, .. } => *result = Some(text),
                TurnItemBody::SystemNotice { message, .. } => *message = text,
                TurnItemBody::Compaction { summary, .. } => *summary = Some(text),
                _ => {
                    return Err(command_error(
                        Reason::Internal,
                        "item has an unexpected blob",
                    ));
                }
            }
        }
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
            let locator = completed.engine_locator.as_ref().ok_or_else(|| {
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
                    *patch = full;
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

fn spawn_close_thread_terminals(host: &Host, thread_ids: Vec<ThreadId>) {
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
                            first_input,
                            project_id: project_id.clone(),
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

#[async_trait]
impl WsHost for Host {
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
    fn overlaid_threads(&self) -> Vec<ThreadId> {
        self.fenced_threads()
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
        let _admission = self.inner.command_lock.lock().await;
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
                dedupe.insert(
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
        crate::bot::attention::serve(self, self.with_fence(card))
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
        handle_for_connection(self, conn_id, Some(conn_alive), command).await
    }

    fn disconnect_ui(&self, conn_id: u64) {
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

    fn watch_settings(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::HostSettings>> {
        Some(self.inner.settings.watch())
    }

    fn watch_computer_use_state(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::ComputerUseControlState>> {
        Some(self.inner.computer_use_state.subscribe())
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
        })
    }

    fn watch_host_status(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        Some(self.watch_admission())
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
        let reading = self
            .inner
            .fleet_reading
            .lock()
            .expect("fleet reading")
            .clone();
        let sample = reading.and_then(|reading| {
            goat2_fleet::host_sample(&reading, status.pressure, status.disk, status.admission)
        });
        let mut snapshot = goat2_fleet::this_device(
            machine.clone(),
            &crate::server::version(),
            sample,
            self.fleet_work(),
        );
        // Remote mesh machines bound and tracked over Pen 2 (Bridge #1).
        if let Some(links) = self.inner.pen_links.lock().expect("pen links").clone() {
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

    async fn query_usage(&self, refresh: bool) -> Option<goat2_contracts::UsageLedgerSnapshot> {
        Some(self.inner.usage_ledger.query(refresh).await)
    }

    async fn diagnostics_snapshot(
        &self,
        opts: crate::diagnostics::HostDiagnosticsOptions,
    ) -> Option<crate::diagnostics::HostDiagnosticsSnapshot> {
        let diag = self.inner.diagnostics.as_ref()?;
        let status = crate::api::WsHost::host_status(self);
        let (pressure, disk, admission) = match status {
            Some(s) => (Some(s.pressure), Some(s.disk), Some(s.admission)),
            None => (None, None, None),
        };
        Some(
            diag.collect_snapshot(opts, pressure, disk, admission, Some(&self.inner.stall))
                .await,
        )
    }

    fn assets(&self) -> Option<Arc<crate::assets::AssetService>> {
        Some(self.inner.assets.clone())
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
        crate::cua::desktop_apps::list_desktop_apps(&ctx, provider.as_deref())
    })
    .await
    .map_err(|_| command_error(Reason::Internal, "could not list desktop apps"))?;

    Ok(CommandValue {
        desktop_apps: Some(listing),
        ..CommandValue::default()
    })
}

/// `handoff_take_over`: validates the thread, open request, and `RequestKind::Handoff`, then
/// executes browser tab or desktop takeover control transition (cancelling active screen cells,
/// yielding the agent cursor with `CursorHideReason::Takeover`, and selecting the target browser
/// tab through the desktop screen relay when attached) without writing any log event, remaining
/// repeatable and state-free per contract.
async fn handoff_take_over(
    host: &Host,
    thread_id: &goat2_contracts::ThreadId,
    request_id: &goat2_contracts::RequestId,
) -> CommandReply {
    use crate::cursor::{CursorHideReason, ScreenTargetKind, ScreenTargetRef};
    use crate::screen::relay::{LOCAL_SCREEN_ENVIRONMENT_ID, TabPort as _, TabSend};
    use goat2_contracts::screen_relay::{ScreenRelayTabId, ScreenTabOutcome, ScreenTabRequest};
    use goat2_contracts::{HandoffTarget, HandoffTargetKnown};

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
    let handoff = request.handoff.as_ref().ok_or_else(|| {
        command_error(
            Reason::InvalidRequest,
            "handoff request is missing target details",
        )
    })?;
    let run_id = request
        .run_id
        .as_ref()
        .or(fold.active_run_id.as_ref())
        .map(|r| r.as_str().to_owned())
        .unwrap_or_default();

    let yield_cursor = |kind: ScreenTargetKind, target_id: &str, generation: u64| {
        let mut target_ref = ScreenTargetRef {
            thread_id: thread_id.clone(),
            id: target_id.to_owned(),
            kind,
            environment_id: LOCAL_SCREEN_ENVIRONMENT_ID.to_owned(),
            run_id: run_id.clone(),
            turn_id: String::new(),
            generation,
        };
        let active_gen = host.inner.cursor_phases.generation_of(&target_ref, None);
        if active_gen > 0 {
            target_ref.generation = active_gen;
        }
        host.inner
            .cursor_phases
            .ended(&target_ref, CursorHideReason::Takeover);
    };

    match &handoff.target {
        HandoffTarget::Known(HandoffTargetKnown::Browser { tab_id }) => {
            host.inner.screen.cancel(thread_id.as_str());
            yield_cursor(ScreenTargetKind::Tab, tab_id.as_str(), 1);
            if host.inner.screen_relay.is_attached() {
                let relay_tab_id =
                    ScreenRelayTabId::new(tab_id.as_str().to_owned()).ok_or_else(|| {
                        command_error(Reason::InvalidRequest, "invalid browser tab id")
                    })?;
                let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
                match host
                    .inner
                    .screen_relay
                    .send(
                        thread_id,
                        ScreenTabRequest::SelectTab {
                            tab_id: Some(relay_tab_id),
                            url: None,
                        },
                        deadline,
                    )
                    .await
                {
                    TabSend::Answered(ScreenTabOutcome::Ok { value, .. }) => {
                        if let Some(gen_val) = value
                            .as_ref()
                            .and_then(|v| v.as_value().get("tabRef"))
                            .and_then(|r| r.get("generation"))
                            .and_then(Value::as_u64)
                        {
                            yield_cursor(ScreenTargetKind::Tab, tab_id.as_str(), gen_val);
                        }
                        Ok(CommandValue::default())
                    }
                    TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => {
                        Err(command_error(
                            Reason::NotAvailable,
                            format!(
                                "browser tab is not available for takeover ({})",
                                reason.as_str()
                            ),
                        ))
                    }
                    TabSend::Answered(_)
                    | TabSend::Unavailable
                    | TabSend::NotSent
                    | TabSend::NoAnswer => Err(command_error(
                        Reason::NotAvailable,
                        "desktop browser relay could not complete takeover",
                    )),
                }
            } else {
                Ok(CommandValue::default())
            }
        }
        HandoffTarget::Known(HandoffTargetKnown::Desktop { control_id }) => {
            host.inner.screen.cancel(thread_id.as_str());
            yield_cursor(ScreenTargetKind::App, control_id.as_str(), 1);
            if let Some(engine) = host.inner.opts.app_engine.as_ref() {
                let _ = engine.set_agent_cursor_enabled(false).await;
            }
            Ok(CommandValue::default())
        }
        HandoffTarget::Unknown(_) => Err(command_error(
            Reason::NotAvailable,
            "this handoff target kind is not supported by this host build",
        )),
    }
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
        let (halted, state) = match self.inner.opts.app_engine.as_ref() {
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
        let _ = self.inner.computer_use_state.send(state);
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
        let _ = self.inner.computer_use_state.send(state);
        resumed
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

#[cfg(test)]
impl Host {
    pub(crate) fn set_machine_for_test(&self, machine: goat2_contracts::MachineRef) {
        let _ = self.inner.machine.set(Ok(machine));
    }
}

#[cfg(test)]
mod dedupe_tests {

    use super::*;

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
                first_input: true,
                project_id: None,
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
    async fn merge_back_shutdown_bounded_admitting_reopens_unknown() {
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
            entered_rx.await.unwrap();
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
                rx.await.unwrap().unwrap();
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
            entered_rx.await.unwrap();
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
                assert_eq!(
                    reopened
                        .command(frame(Some("finished")))
                        .await
                        .unwrap_err()
                        .reason,
                    "unknown_outcome"
                );
                assert_eq!(store.read_after(&target, 0).unwrap().iter().filter(|line| matches!(
                    &line.event, LogEvent::InputAccepted(input) if input.kind == Some(InputKind::MergeBack)
                )).count(), 0);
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
            "reqId":"r","clientRequestId":"k","cwd":"/w","relativePath":"notes/./PATH-SENTINEL.md",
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
                "clientRequestId":"k","cwd":"/w","relativePath":"a.txt","contents":contents}),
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
                first_input: true,
                project_id: None,
            }),
            reply: Ok(CommandValue {
                thread_id: Some(thread_id.clone()),
                input_id: Some(goat2_contracts::InputId::new("in-1")),
                ..Default::default()
            }),
            rerun: false,
        };
        let same_send = Command::SendInput {
            req_id: "r1".into(),
            client_request_id: "c1".into(),
            thread_id: thread_id.clone(),
            text: "hello".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
        };
        let diff_text = Command::SendInput {
            req_id: "r2".into(),
            client_request_id: "c1".into(),
            thread_id: thread_id.clone(),
            text: "other".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
        };
        let diff_cmd = Command::StopThread {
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

    #[test]
    fn mcp_app_model_context_keeps_newest_within_16kib_with_omission_marker() {
        let dir = tempfile::tempdir().unwrap();
        let conv = ThreadId::new("conv-budget");
        let src = ThreadId::new("conv-budget");
        let older_text = format!("OLDER_STATE {}", "a".repeat(10 * 1024));
        let newer_text = format!("NEWER_STATE {}", "b".repeat(10 * 1024));

        upsert_mcp_app_model_context_blocking(
            dir.path(),
            &conv,
            &src,
            &ItemId::new("item-old"),
            "srv",
            "tool",
            Some(&older_text),
        )
        .unwrap();
        // Ensure distinct updated_at/rowid ordering.
        upsert_mcp_app_model_context_blocking(
            dir.path(),
            &conv,
            &src,
            &ItemId::new("item-new"),
            "srv",
            "tool",
            Some(&newer_text),
        )
        .unwrap();

        let rendered =
            mcp_app_model_context_for_provider(dir.path(), &conv).expect("rendered model context");
        assert!(
            rendered.contains("[older MCP app context omitted]"),
            "omission marker expected when older entries exceed 16 KiB budget"
        );
        assert!(
            rendered.contains("NEWER_STATE"),
            "newest app model context must be preserved"
        );
        assert!(
            !rendered.contains("OLDER_STATE"),
            "older app model context should be omitted first"
        );
    }
}
