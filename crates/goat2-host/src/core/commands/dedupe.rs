use std::collections::{HashMap, VecDeque};

use goat2_contracts::{ChatAttachment, LogEvent, ThreadId, ThreadStatus};
use serde_json::Value;

use crate::api::{Command, CommandError, CommandReply, CommandValue, Reason, command_error};
use crate::core::Host;
use crate::core::actor::Refusal;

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
    pub(super) args: Value,
    pub(super) reply: tokio::sync::watch::Receiver<Option<CommandReply>>,
}

const DEDUPE_KEEP: usize = 4096;

/// A command's refusal on its way to the dedupe: the wire error and whether it is a refusal of a
/// passing condition ([passing_refusal]). `passing` never reaches the wire.
#[derive(Debug, Clone)]
pub(crate) struct Refused {
    pub(super) error: CommandError,
    pub(super) passing: bool,
    pub(super) reconcile_fork: bool,
}

impl Refused {
    /// A fork exists, but its parent notification needs reconciliation on retry.
    pub(in crate::core) fn fork_reconcile(error: CommandError) -> Self {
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
    pub(in crate::core) fn passing(reason: Reason, message: impl Into<String>) -> Self {
        Self {
            error: command_error(reason, message),
            passing: true,
            reconcile_fork: false,
        }
    }

    /// A passing refusal preserving an already-constructed wire error (e.g., pre-mutation
    /// validation/availability checks before any repository or remote change).
    pub(in crate::core) fn passing_error(error: CommandError) -> Self {
        Self {
            error,
            passing: true,
            reconcile_fork: false,
        }
    }

    /// The same refusal, replayed by the dedupe.
    pub(super) fn cached(self) -> Self {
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
pub(super) type Executed = Result<CommandValue, Refused>;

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
pub(super) fn passing_refusal(executed: &Executed) -> bool {
    matches!(executed, Err(refused) if refused.passing)
}

/// Keep a command's reply under its clientRequestId and answer it. A refusal of a passing
/// condition only reserves the key with its arguments ([passing_refusal]): a repeat with the same
/// arguments runs again, one with other arguments is a conflict. Only a new key may evict, so a
/// repeat never clears the cache.
// The reply type is the contract's (see [change] for clippy's 128-byte limit).
#[allow(clippy::result_large_err)]
pub(super) fn remember(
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
pub(super) fn args_of(frame: &Command) -> Value {
    let mut value = serde_json::to_value(frame).unwrap_or(Value::Null);
    if let Some(obj) = value.as_object_mut() {
        obj.remove("reqId");
    }
    value
}

/// What the dedupe cache keeps of a command's arguments. A sign-in answer (an API key, terminal
/// input) and a set_provider_instance with environment values carry secrets: only a keyed
/// digest is kept, enough to tell a retry from a different request.
pub(super) fn dedupe_args(frame: &Command) -> Value {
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
pub(super) fn digest_of(args: &Value) -> Value {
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
/// A file save's reply without its path, for the dedupe cache.
#[allow(clippy::result_large_err)]
pub(super) fn without_saved_path(reply: &CommandReply) -> CommandReply {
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
pub(super) fn with_saved_path(reply: CommandReply, frame: &Command) -> CommandReply {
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
pub(super) static REFRESH_ADMISSION: std::sync::Mutex<()> = std::sync::Mutex::new(());
pub(super) enum RefreshAdmission {
    Reply(Box<CommandReply>),
    Wait(tokio::sync::watch::Receiver<Option<CommandReply>>),
    Run(tokio::sync::watch::Sender<Option<CommandReply>>),
}

pub(super) fn fork_admission(
    host: &Host,
    key: &str,
    args: &Value,
    merge: bool,
) -> RefreshAdmission {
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
/// Ends an in-flight entry: with the reply, or (dropped unanswered) with an error for waiters.
pub(super) struct FinishInFlight<'a> {
    pub(super) host: &'a Host,
    pub(super) key: &'a str,
    pub(super) answered: Option<tokio::sync::watch::Sender<Option<CommandReply>>>,
    pub(super) unknown_on_drop: bool,
}

impl FinishInFlight<'_> {
    pub(super) fn answer(&mut self, reply: CommandReply) {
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
