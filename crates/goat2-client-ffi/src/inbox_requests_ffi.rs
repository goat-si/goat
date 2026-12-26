//! UniFFI surface of [goat2_client_core::inbox_requests]: the Inbox lists of every paired computer as one list, the request
//! behind a summary, and one request from its summary to its answer. Swift and Kotlin call these instead of each keeping its
//! own maps by request id.
//!
//! An app keeps one [InboxFleetHandle] per signed-in client:
//! 1. `set_computers` whenever a computer is paired, renamed, connected or disconnected.
//! 2. `apply_list` with the whole `items` array of an `inbox` frame (all parts of a split one joined), under the environment
//!    id of the socket it came on. `remove_computer` when the pairing ends.
//! 3. `rows` for the list. A row names the record to draw by `environment_id` and `item_id`.
//! 4. `answer_target` for every answer: from a card, a notification or a link.
//!
//! Synchronous and thread-safe. Nothing here takes a secret value.

use std::sync::{Mutex, MutexGuard, PoisonError};

use goat2_client_core::inbox_requests as core;
use serde_json::Value;

/// Most bytes of lines one [inbox_open_requests] call may hold.
const MAX_LINES_JSON_BYTES: usize = core::fleet::MAX_INBOX_LIST_JSON_BYTES;

/// `From` both ways between an exported enum and the core's, for enums without data.
macro_rules! same_enum {
    ($ffi:ident, $core:path, [$($variant:ident),+ $(,)?]) => {
        impl From<$core> for $ffi {
            fn from(value: $core) -> Self {
                use $core as Core;
                match value { $(Core::$variant => Self::$variant),+ }
            }
        }
        impl From<$ffi> for $core {
            fn from(value: $ffi) -> Self {
                use $core as Core;
                match value { $($ffi::$variant => Core::$variant),+ }
            }
        }
    };
}

/// What a request asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiInboxRequestKind {
    Approval,
    Question,
    Decision,
    Resend,
    Signin,
    Secret,
    Handoff,
    /// A kind this version does not know. Show it and open its thread.
    Unsupported,
}
same_enum!(
    FfiInboxRequestKind,
    core::InboxRequestKind,
    [
        Approval,
        Question,
        Decision,
        Resend,
        Signin,
        Secret,
        Handoff,
        Unsupported
    ]
);

/// How far a listed request is from being answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiInboxReadiness {
    /// The list holds the whole request.
    Ready,
    /// The list holds a summary or a shortened copy. Read the thread first.
    NeedsLoading,
    /// Only the app of the computer that asks takes this answer.
    OwnerOnly,
    /// This version cannot answer it. The thread shows it.
    Unsupported,
}
same_enum!(
    FfiInboxReadiness,
    core::InboxReadiness,
    [Ready, NeedsLoading, OwnerOnly, Unsupported]
);

/// One answer a person can give.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiInboxAction {
    Accept,
    AcceptForSession,
    /// Only for a sign-in: the host refuses it for an approval.
    AcceptAlways,
    Decline,
    Cancel,
    /// A question's answers, or typed words for a decision.
    Answer,
    /// One of a decision's options.
    Decide,
    Resend,
    Drop,
    /// Opens the browser tab or desktop that a handoff holds. The request stays open.
    TakeOver,
    Save,
    SaveLogin,
    SaveCard,
    /// A secret that a password manager holds. Never listed by [inbox_available_actions]: offer it when the app has a provider.
    Reference,
}
same_enum!(
    FfiInboxAction,
    core::InboxAction,
    [
        Accept,
        AcceptForSession,
        AcceptAlways,
        Decline,
        Cancel,
        Answer,
        Decide,
        Resend,
        Drop,
        TakeOver,
        Save,
        SaveLogin,
        SaveCard,
        Reference
    ]
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiInboxRequestPhase {
    /// The list holds a summary. The thread was not read yet.
    NeedsLoading,
    Loading,
    /// The whole request is on screen and waits for an answer.
    Ready,
    Submitting,
    /// This device answered it. The list may not have caught up.
    Resolved,
    /// Not open any more: answered elsewhere, withdrawn, or replaced by another one.
    Stale,
    /// Its thread could not be read.
    Unreachable,
    OwnerOnly,
    Unsupported,
}
same_enum!(
    FfiInboxRequestPhase,
    core::InboxRequestPhase,
    [
        NeedsLoading,
        Loading,
        Ready,
        Submitting,
        Resolved,
        Stale,
        Unreachable,
        OwnerOnly,
        Unsupported
    ]
);

/// What became of an answer that was not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiInboxAnswerFailure {
    /// The request is not open any more.
    Closed,
    /// The host refused this answer. Another one can be sent, with a new key.
    Refused,
    /// Nobody knows whether it arrived. The same answer goes again with the same key.
    Unknown,
}
same_enum!(
    FfiInboxAnswerFailure,
    core::InboxAnswerFailure,
    [Closed, Refused, Unknown]
);

/// Why no answer can be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiInboxAnswerRefusal {
    #[error("no list holds this request")]
    NotFound,
    #[error("more than one request fits")]
    Ambiguous,
    #[error("only the computer that asks takes this answer")]
    OwnerOnly,
    #[error("the request has to be read from its thread first")]
    NeedsLoading,
    #[error("the list names another request now")]
    RequestChanged,
    #[error("this version cannot answer the request")]
    Unsupported,
}
same_enum!(
    FfiInboxAnswerRefusal,
    core::InboxAnswerRefusal,
    [
        NotFound,
        Ambiguous,
        OwnerOnly,
        NeedsLoading,
        RequestChanged,
        Unsupported
    ]
);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiInboxListError {
    #[error("the JSON is over {max_bytes} bytes")]
    TooLarge { max_bytes: u64 },
    #[error("not a JSON array: {reason}")]
    InvalidJson { reason: String },
}

impl From<core::InboxListError> for FfiInboxListError {
    fn from(error: core::InboxListError) -> Self {
        match error {
            core::InboxListError::TooLarge { max_bytes } => Self::TooLarge { max_bytes },
            core::InboxListError::InvalidJson { reason } => Self::InvalidJson { reason },
        }
    }
}

/// A computer this device is paired with.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInboxComputer {
    pub environment_id: String,
    /// The id a hub uses for this computer. Without it a hub's summary of its requests is listed as another computer's.
    pub node_id: Option<String>,
    pub name: Option<String>,
    pub is_connected: bool,
}

/// The `machine` a command to a hub names.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInboxMachineRef {
    pub node_id: String,
    pub name: String,
}

impl From<core::InboxMachineRef> for FfiInboxMachineRef {
    fn from(machine: core::InboxMachineRef) -> Self {
        Self {
            node_id: machine.node_id,
            name: machine.name,
        }
    }
}

/// What decides the answers of a request besides its phase.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInboxRequestFacts {
    pub kind: FfiInboxRequestKind,
    /// The choices an approval names, as on the wire. Empty means the standard ones.
    pub approval_decisions: Vec<String>,
    /// A decision that lists options.
    pub has_options: bool,
    /// What a secret request asks for (`login`, `card`, `code`, `secret`). `nil` while it is not known.
    pub secret_kind: Option<String>,
    /// Whether an approval's prompt and reason show the whole action (`false` when hidden facts exist or omitted).
    #[uniffi(default = false)]
    pub exact: bool,
}

impl From<core::InboxRequestFacts> for FfiInboxRequestFacts {
    fn from(facts: core::InboxRequestFacts) -> Self {
        Self {
            kind: facts.kind.into(),
            approval_decisions: facts.approval_decisions,
            has_options: facts.has_options,
            secret_kind: facts.secret_kind,
            exact: facts.exact,
        }
    }
}

impl From<FfiInboxRequestFacts> for core::InboxRequestFacts {
    fn from(facts: FfiInboxRequestFacts) -> Self {
        Self {
            kind: facts.kind.into(),
            approval_decisions: facts.approval_decisions,
            has_options: facts.has_options,
            secret_kind: facts.secret_kind,
            exact: facts.exact,
        }
    }
}

/// One request, listed once however many computers know of it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInboxRow {
    /// Names the request, whichever computer's record is shown. Use it as the identity of the card.
    pub key: String,
    /// The computer whose record is shown, and the record's item id.
    pub environment_id: String,
    pub item_id: String,
    /// The computer that asks: its environment id when this device is paired with it, else its node id.
    pub owner_id: String,
    pub owner_name: Option<String>,
    /// The thread's id on the computer that asks.
    pub thread_id: String,
    /// `nil` while only the thread names the request.
    pub request_id: Option<String>,
    pub title: String,
    /// RFC 3339, as the host wrote it.
    pub created_at: String,
    pub readiness: FfiInboxReadiness,
    /// Changes when a summary stands for the thread's next request. Pass it with `listed`.
    pub revision: String,
    pub facts: FfiInboxRequestFacts,
    /// Asked of the parent agent first, so it does not count as waiting for the person.
    pub routed_to_parent: bool,
    /// The computer that takes the answer, and the `machine` the command names when that one is a hub.
    pub route_environment_id: String,
    pub route_machine: Option<FfiInboxMachineRef>,
    pub is_connected: bool,
}

impl From<core::InboxRow> for FfiInboxRow {
    fn from(row: core::InboxRow) -> Self {
        Self {
            key: row.key,
            environment_id: row.environment_id,
            item_id: row.item_id,
            owner_id: row.owner_id,
            owner_name: row.owner_name,
            thread_id: row.thread_id,
            request_id: row.request_id,
            title: row.title,
            created_at: row.created_at,
            readiness: row.readiness.into(),
            revision: row.revision,
            facts: row.facts.into(),
            routed_to_parent: row.routed_to_parent,
            route_environment_id: row.route_environment_id,
            route_machine: row.route_machine.map(Into::into),
            is_connected: row.is_connected,
        }
    }
}

/// What a card, a notification or a link knows about a request.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInboxRequestRef {
    /// The computer that listed or announced it.
    pub environment_id: Option<String>,
    /// The thread, with or without the `goat2-remote:` form, and never with an app's own environment prefix.
    pub thread_id: Option<String>,
    /// An item id. An id that names no item is read as a request id.
    pub item_id: Option<String>,
    pub request_id: Option<String>,
}

impl From<FfiInboxRequestRef> for core::InboxRequestRef {
    fn from(wanted: FfiInboxRequestRef) -> Self {
        Self {
            environment_id: wanted.environment_id,
            thread_id: wanted.thread_id,
            item_id: wanted.item_id,
            request_id: wanted.request_id,
        }
    }
}

/// Where one answer goes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInboxAnswerTarget {
    pub environment_id: String,
    /// Goes into the command as `machine` when it is set.
    pub machine: Option<FfiInboxMachineRef>,
    pub thread_id: String,
    pub request_id: String,
    pub key: String,
    pub is_connected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiInboxListReport {
    /// False when the list says the same as the one before.
    pub changed: bool,
    pub listed: u32,
}

/// The Inbox lists of every paired computer. Each computer's records stay its own, so a hub's summary never replaces the
/// record of the computer that asks, and dropping one list never drops a record of another.
#[derive(Debug, Default, uniffi::Object)]
pub struct InboxFleetHandle {
    fleet: Mutex<core::InboxFleet>,
}

impl InboxFleetHandle {
    fn lock(&self) -> MutexGuard<'_, core::InboxFleet> {
        self.fleet.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[uniffi::export]
impl InboxFleetHandle {
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces what is known about the paired computers. Lists stay. Returns whether anything changed.
    pub fn set_computers(&self, computers: Vec<FfiInboxComputer>) -> bool {
        self.lock().set_computers(
            computers
                .into_iter()
                .map(|computer| core::InboxComputer {
                    environment_id: computer.environment_id,
                    node_id: computer.node_id,
                    name: computer.name,
                    is_connected: computer.is_connected,
                })
                .collect(),
        )
    }

    /// Takes the whole list of one computer in place of its last one. A list that cannot be read changes nothing.
    pub fn apply_list(
        &self,
        environment_id: String,
        items_json: String,
    ) -> Result<FfiInboxListReport, FfiInboxListError> {
        let report = self.lock().apply_list_json(&environment_id, &items_json)?;
        Ok(FfiInboxListReport {
            changed: report.changed,
            listed: report.listed,
        })
    }

    /// Drops one computer and its list. Returns whether it was known.
    pub fn remove_computer(&self, environment_id: String) -> bool {
        self.lock().remove_computer(&environment_id)
    }

    /// The open requests of all connected computers, each once, newest first.
    pub fn rows(&self) -> Vec<FfiInboxRow> {
        self.lock().rows().into_iter().map(Into::into).collect()
    }

    /// The row that a card, a notification or a link means.
    pub fn find(&self, wanted: FfiInboxRequestRef) -> Result<FfiInboxRow, FfiInboxAnswerRefusal> {
        let row = self.lock().find(&wanted.into())?;
        Ok(row.into())
    }

    /// Where an answer goes. `loaded_request_id` is the request that was read from the thread and is on screen, or `nil`
    /// when the person answers from the list. The answer goes to that very request or nowhere.
    pub fn answer_target(
        &self,
        wanted: FfiInboxRequestRef,
        loaded_request_id: Option<String>,
    ) -> Result<FfiInboxAnswerTarget, FfiInboxAnswerRefusal> {
        let target = self
            .lock()
            .answer_target(&wanted.into(), loaded_request_id.as_deref())?;
        Ok(FfiInboxAnswerTarget {
            environment_id: target.environment_id,
            machine: target.machine.map(Into::into),
            thread_id: target.thread_id,
            request_id: target.request_id,
            key: target.key,
            is_connected: target.is_connected,
        })
    }
}

/// What a list says about a request.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInboxListedRequest {
    pub request_id: Option<String>,
    pub kind: FfiInboxRequestKind,
    /// The words the list shows for it, such as its title and its summary.
    pub words: Vec<String>,
}

/// An open request of a thread, with all its log says about it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInboxOpenRequest {
    pub request_id: String,
    pub kind: FfiInboxRequestKind,
    /// The texts a list can show for it, its summary first.
    pub texts: Vec<String>,
    pub facts: FfiInboxRequestFacts,
    /// `needs_loading` when the lines read so far lack its content. Read older ones then.
    pub readiness: FfiInboxReadiness,
    /// The `request.opened` line, or the same request as a checkpoint lists it.
    pub opened_json: String,
    /// The approval or question item, when the lines hold it.
    pub item_json: Option<String>,
}

/// The open requests that a stretch of a thread's log leaves, oldest first. `lines_json` is the JSON array of its lines.
#[uniffi::export]
pub fn inbox_open_requests(
    lines_json: String,
) -> Result<Vec<FfiInboxOpenRequest>, FfiInboxListError> {
    if lines_json.len() > MAX_LINES_JSON_BYTES {
        return Err(FfiInboxListError::TooLarge {
            max_bytes: MAX_LINES_JSON_BYTES as u64,
        });
    }
    let lines: Vec<Value> =
        serde_json::from_str(&lines_json).map_err(|error| FfiInboxListError::InvalidJson {
            reason: format!("line {} column {}", error.line(), error.column()),
        })?;
    Ok(core::open_requests(&lines)
        .into_iter()
        .map(|request| FfiInboxOpenRequest {
            request_id: request.open.request_id,
            kind: request.open.kind.into(),
            texts: request.open.texts,
            facts: request.facts.into(),
            readiness: request.readiness.into(),
            opened_json: request.opened.to_string(),
            item_json: request.item.map(|item| item.to_string()),
        })
        .collect())
}

/// The request id among `open` (oldest first) that a listed summary stands for. `keeping` is the request on screen, and
/// `answered` are the ones this device answered.
#[uniffi::export]
pub fn inbox_match_request(
    listed: FfiInboxListedRequest,
    open: Vec<FfiInboxOpenRequest>,
    keeping: Option<String>,
    answered: Vec<String>,
) -> Option<String> {
    let listed = core::InboxListedRequest {
        request_id: listed.request_id,
        kind: listed.kind.into(),
        words: listed.words,
    };
    let open: Vec<core::InboxOpenRequest> = open
        .into_iter()
        .map(|request| core::InboxOpenRequest {
            request_id: request.request_id,
            kind: request.kind.into(),
            texts: request.texts,
        })
        .collect();
    core::match_open_request(&listed, &open, keeping.as_deref(), &answered)
        .map(|request| request.request_id.clone())
}

/// True for a full access escalation. Only a person in the app of the computer that asks may answer one.
#[uniffi::export]
pub fn inbox_is_owner_only_request(request_id: String) -> bool {
    core::is_owner_only_request(&request_id)
}

/// The answers that can be sent now. Empty unless the phase is `ready` and this device may operate the computer that takes
/// the answer.
#[uniffi::export]
pub fn inbox_available_actions(
    facts: FfiInboxRequestFacts,
    phase: FfiInboxRequestPhase,
    can_operate: bool,
) -> Vec<FfiInboxAction> {
    core::available_actions(&facts.into(), phase.into(), can_operate)
        .into_iter()
        .map(Into::into)
        .collect()
}

/// How an answer is sent.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInboxActionCommand {
    /// `resolve_request`, `answer_secret_request` or `handoff_take_over`.
    pub command: String,
    /// The `outcome` of a `resolve_request`.
    pub outcome: Option<String>,
    /// The `answer.type` of an `answer_secret_request`. The app adds the values.
    pub answer_type: Option<String>,
    /// The request stays open after the host accepted this. Pass it with `accepted`.
    pub keeps_open: bool,
}

/// The command for an answer, or `nil` when the host takes no such answer for this kind.
#[uniffi::export]
pub fn inbox_action_command(
    kind: FfiInboxRequestKind,
    action: FfiInboxAction,
) -> Option<FfiInboxActionCommand> {
    core::action_command(kind.into(), action.into()).map(|command| FfiInboxActionCommand {
        command: command.command,
        outcome: command.outcome,
        answer_type: command.answer_type,
        keeps_open: command.keeps_open,
    })
}

/// One request on screen. Start with [inbox_request_state_new] and send `listed` with its row.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInboxRequestState {
    pub phase: FfiInboxRequestPhase,
    /// The request on screen. Every answer names it.
    pub request_id: Option<String>,
    pub listed_request_id: Option<String>,
    pub is_listed: bool,
    pub listed_readiness: FfiInboxReadiness,
    pub listed_revision: String,
    /// The revision that the request on screen belongs to.
    pub revision: String,
    /// Requests this device answered here. Pass them to [inbox_match_request].
    pub answered_request_ids: Vec<String>,
    /// The last answer may or may not have arrived. Send the same answer again with the same key.
    pub is_unconfirmed: bool,
}

impl From<core::InboxRequestState> for FfiInboxRequestState {
    fn from(state: core::InboxRequestState) -> Self {
        Self {
            phase: state.phase.into(),
            request_id: state.request_id,
            listed_request_id: state.listed_request_id,
            is_listed: state.is_listed,
            listed_readiness: state.listed_readiness.into(),
            listed_revision: state.listed_revision,
            revision: state.revision,
            answered_request_ids: state.answered_request_ids,
            is_unconfirmed: state.is_unconfirmed,
        }
    }
}

impl From<FfiInboxRequestState> for core::InboxRequestState {
    fn from(state: FfiInboxRequestState) -> Self {
        Self {
            phase: state.phase.into(),
            request_id: state.request_id,
            listed_request_id: state.listed_request_id,
            is_listed: state.is_listed,
            listed_readiness: state.listed_readiness.into(),
            listed_revision: state.listed_revision,
            revision: state.revision,
            answered_request_ids: state.answered_request_ids,
            is_unconfirmed: state.is_unconfirmed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiInboxRequestEvent {
    /// A list shows the row, with the row's own values.
    Listed {
        request_id: Option<String>,
        readiness: FfiInboxReadiness,
        revision: String,
    },
    /// No list shows the row any more.
    Unlisted,
    /// The person opened the card or asked to try again: its thread is being read.
    Load,
    /// The thread has this request. `readiness` is the one of its [FfiInboxOpenRequest].
    Loaded {
        request_id: String,
        readiness: FfiInboxReadiness,
    },
    /// The thread was read and has no such open request.
    LoadedNothing,
    LoadFailed,
    Submit {
        request_id: String,
    },
    /// The host accepted it. `keeps_open` is the one of its [FfiInboxActionCommand].
    Accepted {
        keeps_open: bool,
    },
    /// An answer that was taken for accepted was refused after all, for example by an outbox that sent it later.
    Reopened {
        request_id: String,
    },
    /// See [inbox_answer_failure].
    Failed {
        failure: FfiInboxAnswerFailure,
    },
}

impl From<FfiInboxRequestEvent> for core::InboxRequestEvent {
    fn from(event: FfiInboxRequestEvent) -> Self {
        use FfiInboxRequestEvent as E;
        match event {
            E::Listed {
                request_id,
                readiness,
                revision,
            } => Self::Listed {
                request_id,
                readiness: readiness.into(),
                revision,
            },
            E::Unlisted => Self::Unlisted,
            E::Load => Self::Load,
            E::Loaded {
                request_id,
                readiness,
            } => Self::Loaded {
                request_id,
                readiness: readiness.into(),
            },
            E::LoadedNothing => Self::LoadedNothing,
            E::LoadFailed => Self::LoadFailed,
            E::Submit { request_id } => Self::Submit { request_id },
            E::Accepted { keeps_open } => Self::Accepted { keeps_open },
            E::Reopened { request_id } => Self::Reopened { request_id },
            E::Failed { failure } => Self::Failed {
                failure: failure.into(),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInboxTransition {
    pub state: FfiInboxRequestState,
    /// False when the event does not fit the state, which then stays as it was. Send an answer only after a `submit` that was
    /// applied.
    pub is_applied: bool,
}

#[uniffi::export]
pub fn inbox_request_state_new() -> FfiInboxRequestState {
    core::InboxRequestState::default().into()
}

/// The state after an event.
#[uniffi::export]
pub fn inbox_request_transition(
    state: FfiInboxRequestState,
    event: FfiInboxRequestEvent,
) -> FfiInboxTransition {
    let next = core::transition(&state.into(), &event.into());
    FfiInboxTransition {
        state: next.state.into(),
        is_applied: next.is_applied,
    }
}

/// What the `reason` of a refused command means for the answer. `nil` when no answer came back.
#[uniffi::export]
pub fn inbox_answer_failure(reason: Option<String>) -> FfiInboxAnswerFailure {
    core::classify_answer_failure(reason.as_deref()).into()
}

#[cfg(test)]
#[path = "inbox_requests_ffi_tests.rs"]
mod tests;
