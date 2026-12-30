//! The command dedupe cache: remembered replies and the inputs rebuilt from the log.

use std::collections::{HashMap, VecDeque};

use goat2_contracts::{ChatAttachment, ThreadId};
use serde_json::Value;

use crate::api::{Command, CommandReply, Reason, command_error};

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
    /// `input.accepted.quotedMessage`, compared by [same_words].
    pub quoted_message: Option<Box<goat2_contracts::QuotedMessage>>,
}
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
                    quoted_message,
                    ..
                } => {
                    (*thread_id == rebuilt.thread_id || addresses_a_bot(context_records))
                        && same_words(quoted_message.as_deref(), text, rebuilt)
                        && *model_override == rebuilt.model_override
                        && same_sent_attachments(
                            attachments.as_deref().unwrap_or(&[]),
                            &rebuilt.attachments,
                        )
                        && same_logged_records(context_records, &rebuilt.context_records)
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

/// A resent send_input's text and quote against the logged ones. The first attempt can have gone out
/// before this host knew quotes (or through a machine that did not), with the quote written into the
/// text: the same message in its older form is this send, not another one.
fn same_words(
    quote: Option<&goat2_contracts::QuotedMessage>,
    text: &str,
    logged: &RebuiltInput,
) -> bool {
    match (quote, logged.quoted_message.as_deref()) {
        (Some(quote), None) => goat2_contracts::fallback_text(quote, text) == logged.text,
        (None, Some(quote)) => text == goat2_contracts::fallback_text(quote, &logged.text),
        // The host fills in the thread a rerouted quote came from.
        (Some(quote), Some(kept)) => {
            text == logged.text
                && goat2_contracts::QuotedMessage {
                    source_thread_id: kept.source_thread_id.clone(),
                    ..quote.clone()
                } == *kept
        }
        (None, None) => text == logged.text,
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
    pub entries: HashMap<String, (u64, DedupeEntry)>,
    pub starts: HashMap<String, (Option<std::time::Instant>, DedupeEntry)>,
    pub order: VecDeque<(String, u64)>,
    pub reads: HashMap<String, DedupeEntry>,
    pub read_order: VecDeque<String>,
    pub patch_provider_outcomes: HashMap<String, (bool, goat2_contracts::ProviderCodeMode)>,
    pub seq: u64,
    pub capacity: usize,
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

    pub fn insert_read(&mut self, key: String, entry: DedupeEntry) {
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

    pub fn evict_overflow(&mut self) {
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

    pub fn patch_provider_outcome(
        &self,
        key: &str,
    ) -> Option<(bool, goat2_contracts::ProviderCodeMode)> {
        self.patch_provider_outcomes.get(key).copied()
    }

    pub fn insert_patch_provider_outcome(
        &mut self,
        key: String,
        outcome: (bool, goat2_contracts::ProviderCodeMode),
    ) {
        if self.capacity > 0 {
            self.patch_provider_outcomes.insert(key, outcome);
        }
    }

    pub fn compact_order(&mut self) {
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
pub struct InFlight {
    pub args: Value,
    pub reply: tokio::sync::watch::Receiver<Option<CommandReply>>,
}

const DEDUPE_KEEP: usize = 4096;
const START_OUTCOME_TTL: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// Whether a resent `send_input` addresses a bot: the host logged it on that bot's chat, not the one it names.
fn addresses_a_bot(records: &Option<Vec<goat2_contracts::ComposerContextRecord>>) -> bool {
    records.iter().flatten().any(|r| r.bot_target().is_some())
}

/// A resent `send_input`'s records against the ones logged for it, without the `bot` record the host consumed.
fn same_logged_records(
    sent: &Option<Vec<goat2_contracts::ComposerContextRecord>>,
    logged: &[goat2_contracts::ComposerContextRecord],
) -> bool {
    sent.iter()
        .flatten()
        .filter(|r| r.bot_target().is_none())
        .eq(logged)
}

pub fn args_of(frame: &Command) -> Value {
    let mut value = serde_json::to_value(frame).unwrap_or(Value::Null);
    if let Some(obj) = value.as_object_mut() {
        obj.remove("reqId");
    }
    value
}

/// What the dedupe cache keeps of a command's arguments. A sign-in answer (an API key, terminal
/// input) and a set_provider_instance with environment values carry secrets: only a keyed
/// digest is kept, enough to tell a retry from a different request.
pub fn dedupe_args(frame: &Command) -> Value {
    // Defense-in-depth (docs/structure/71 I-3): secret commands bypass the dedupe cache altogether
    // and must never even be serialized into a temporary JSON value here.
    if matches!(
        frame,
        Command::AnswerSecretRequest { .. }
            | Command::OpenSecretIntake { .. }
            | Command::AnswerSecretEnvelope { .. }
            | Command::RemoteVault { .. }
            | Command::MachineCheck { .. }
            | Command::SecretProviders { .. }
            | Command::ListSecrets { .. }
            | Command::CreateSecret { .. }
            | Command::RotateSecret { .. }
            | Command::RevokeSecret { .. }
            | Command::SlackChannel { .. }
            | Command::BotChannel { .. }
            | Command::ProactiveAction { .. }
    ) || frame.is_vault()
    {
        return Value::Null;
    }
    let args = args_of(frame);
    let secret = match frame {
        // A sign-in answer, or the address a browser came back to (it holds the sign-in code).
        Command::ProviderAuthRespond { .. } | Command::ProviderAuthComplete { .. } => true,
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
                        && (goat2_host_engines::providers::settings::is_secret_config_key(
                            driver, k,
                        ) || matches!(
                            k.as_str(),
                            goat2_host_engines::providers::settings::API_KEY
                                | goat2_host_engines::providers::settings::SERVER_PASSWORD
                        ))
                })
        }
        // An edited replay body can hold customer data or credentials, as the request it stands for.
        Command::ReplayWebhookDelivery {
            payload_override: Some(_),
            ..
        } => true,
        // External MCP server upserts carry write-only env/header secrets: digest only.
        Command::UpsertMcpServer { .. } => true,
        // SSH host prepare may carry a Pen 2 join code secret: digest only.
        Command::SshHostPrepare {
            join_code: Some(_), ..
        } => true,
        // Machine join invite carries a single-use Pen 2 join token secret: digest only.
        Command::MachineJoinInvite { .. } => true,
        _ => false,
    };
    if secret { digest_of(&args) } else { args }
}

/// SHA-256 over a random per-process key and the arguments: a short answer (such as y) cannot be
/// recovered from the cache by trying candidates.
pub fn digest_of(args: &Value) -> Value {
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
#[allow(clippy::result_large_err)] // reason: large error type kept as is, moved unchanged from core/commands.rs
pub fn without_saved_path(reply: &CommandReply) -> CommandReply {
    super::command_receipts::without_folder_path(reply.clone()).map(|mut value| {
        if let Some(written) = value.workspace_file_written.as_mut() {
            written.relative_path.clear();
        }
        value
    })
}

/// A cached file save's reply with its path rebuilt from the retry's arguments (the same arguments,
/// so the same path); any other reply unchanged.
#[allow(clippy::result_large_err)] // reason: large error type kept as is, moved unchanged from core/commands.rs
pub fn with_saved_path(reply: CommandReply, frame: &Command) -> CommandReply {
    let Command::WorkspaceWriteFile { relative_path, .. } = frame else {
        let args = serde_json::to_value(frame).unwrap_or_default();
        return super::command_receipts::with_folder_path(reply, &args);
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
