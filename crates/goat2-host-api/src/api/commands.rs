//! UI commands over the WebSocket: the command variants of `goat2_contracts::ClientFrame`
//! (send_input, start_thread, stop_thread, resume_queue, resolve_request, archive_thread,
//! rename_thread, change_thread, edit_queued, cancel_queued, reorder_queued, promote_to_steer,
//! create_bot), answered by `HostFrame::CommandResult`.
//!
//! Dedupe rule (owner 2026-11-28): every command is deduped by `clientRequestId`. Same id and
//! same arguments returns the first execution's value or error again (no new log line); same id
//! and different arguments is refused with `idempotency_conflict`. The reply always carries the
//! current frame's `reqId` (the WebSocket module sets it).
//! A refusal marked passing at its site (a condition that can pass, such as the session's
//! terminal UI holding the thread or the child budget being full, refused before the command
//! wrote or sent anything): the id stays bound to its arguments, but a repeat runs again instead
//! of getting that refusal back. Every unmarked refusal is replayed (P3-T;
//! `core::commands::passing_refusal` lists the marked sites).
//!
//! Errors are v1 `AgentSurfaceError` (`code` from v1 `AgentSurfaceErrorCode`, `reason` the
//! domain literal), contracts R7.

pub use goat2_contracts::{
    AgentSurfaceErrorCode, BotProfile, ClientFrame as Command, CommandError, CommandValue,
};

pub type CommandReply = Result<CommandValue, CommandError>;

/// Why an actor or thread action refused a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: Reason,
    pub message: String,
    /// Set only by [Refusal::passing]: a refusal of a passing condition, given before the
    /// request wrote or sent anything, that the command dedupe lets a repeat run again.
    pub passing: bool,
    /// Optional structured wire details forwarded to `CommandError::details`.
    pub details: Option<serde_json::Value>,
}

impl Refusal {
    pub fn new(code: Reason, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            passing: false,
            details: None,
        }
    }

    /// An answer that only a person in GOAT itself can give.
    pub fn local_person_only() -> Self {
        Self::new(
            Reason::NotAllowed,
            "this approval requires a person in the local app",
        )
    }

    pub fn with_details(mut self, details: serde_json::Value) -> Self {
        self.details = Some(details);
        self
    }

    /// A refusal of a passing condition (the terminal UI holds the thread, a service is
    /// momentarily unavailable), given before anything was written or sent.
    pub fn passing(code: Reason, message: impl Into<String>) -> Self {
        Self {
            passing: true,
            ..Self::new(code, message)
        }
    }

    /// Whether the request surely left nothing behind. Not so for a thread out of use, although a
    /// repeat may run again: the line whose write failed is only dropped by the thread's recovery,
    /// and a host that dies before that can still find it in the log.
    pub fn nothing_written(&self) -> bool {
        self.passing && !matches!(self.code, Reason::RestartRequired | Reason::PartlyMoved)
    }
}

/// The domain reasons a command can fail with (contracts R7), each with its v1 code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reason {
    ThreadNotFound,
    ProjectNotFound,
    RequestNotFound,
    RunNotFound,
    NoActiveRun,
    /// A thread file (asset service) that is missing or gone; create_asset_url (lane C).
    AttachmentNotFound,
    /// send_input names an attachment with no finished upload on that thread (C5-36).
    AttachmentNotUploaded,
    BotNotFound,
    NotAllowed,
    /// Caller's runtime mode ceiling is narrower than the target thread's current runtime mode.
    RuntimeModeEscalationDenied,
    /// A thread in Plan mode sent instructions to a thread that is not in Plan mode.
    InteractionModeEscalationDenied,
    CrossContextCapabilityDenied,
    ReadOnlyWorkerParentOnly,
    CapabilityDenied,
    SteerRefused,
    /// The thread received another run before settlement.
    StaleRun,
    IdempotencyConflict,
    /// The caller's optimistic `expectedQueueRevision` does not match the thread's current queue revision.
    QueueRevisionMismatch,
    NotQueued,
    /// `queued_run.start` on a thread that is not stopped (no Stop hold, or a run active or
    /// starting).
    ThreadRunning,
    /// `queued_run.start` while an earlier run waits for resend or drop.
    ResendHeld,
    ChildBudget,
    PayloadTooLarge,
    InvalidRequest,
    /// An argument outside the values this build takes (e.g. a send `mode` it does not know),
    /// refused before anything was written (MCP's `invalid_params`).
    InvalidParams,
    /// The bot's notes changed since the caller's revision (\`write_bot_notes\`).
    NotesChanged,
    /// A command this host build does not serve yet (Part 2 frames whose module is not in).
    NotAvailable,
    /// The thread's log could not be written: it takes no more writes until the host restarts.
    RestartRequired,
    /// No provider instance of that id (v1 `provider_not_found`).
    ProviderNotFound,
    /// `set_provider_instance` with `createOnly` named an instance that is already there.
    InstanceExists,
    /// No external MCP server with that name (W4-3).
    McpServerNotFound,
    /// No global skill with that name (W4-3).
    SkillNotFound,
    /// The provider's driver is not built into this host.
    DriverUnavailable,
    /// No remote machine bound to that device id, or no identity alert for that node (R-D).
    MachineNotFound,
    /// A remote machine's identity changed since the person saw it (trust_machine, R-D).
    IdentityChanged,
    /// remove_phones revoked, but the phone list could not be saved (R-D).
    PhonesNotSaved,
    /// remove_phones dropped the phones here, but the Pen node has not taken the smaller list yet; the host keeps
    /// sending it and refuses those phones itself meanwhile (R-D).
    PhonesNotRevokedAtNode,
    /// This machine lists the most phones it can (8, R-D).
    PhonesFull,
    /// Too many thread searches running or waiting on one connection (search_threads, P5-S).
    SearchBusy,
    /// A phone pairing was answered already (R-D).
    AlreadyAnswered,
    /// No phone pairing of that id waits (R-D).
    PairingNotFound,
    /// No scheduled task with that id exists.
    ScheduledTaskNotFound,
    /// A scheduled task is already dispatching a firing.
    ScheduledTaskBusy,
    /// create_phone_invite resent with the same clientRequestId (R-D; never a replay of the QR).
    InviteAlreadyCreated,
    /// An external operation may have succeeded, so repeating it is unsafe.
    UnknownOutcome,
    /// A provider move whose context handoff has not settled yet (G16, C5-24): a second move
    /// waits for it.
    HandoffPending,
    /// A move of a thread to a project stopped after some of its side chats had moved; the same
    /// move again takes the rest.
    PartlyMoved,
    /// A thread's workspace folder did not answer a disk check in time (a stuck disk, network
    /// share or macOS permission prompt); the request failed and the host keeps serving.
    WorkspaceNotResponding,
    /// The Pool's main bot (GOAT2_POOL=1): the brain permit of its MCP call ran out before the
    /// thread took the write; nothing was done.
    BrainFenced,
    Internal,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ThreadNotFound => "thread_not_found",
            Self::ProjectNotFound => "project_not_found",
            Self::RequestNotFound => "request_not_found",
            Self::RunNotFound => "run_not_found",
            Self::NoActiveRun => "no_active_run",
            Self::AttachmentNotFound => "attachment_not_found",
            Self::AttachmentNotUploaded => "attachment_not_uploaded",
            Self::BotNotFound => "bot_not_found",
            Self::NotAllowed => "not_allowed",
            Self::RuntimeModeEscalationDenied => "runtime_mode_escalation_denied",
            Self::InteractionModeEscalationDenied => "interaction_mode_escalation_denied",
            Self::CrossContextCapabilityDenied => "cross_context_capability_denied",
            Self::ReadOnlyWorkerParentOnly => "read_only_worker_parent_only",
            Self::CapabilityDenied => "capability_denied",
            Self::SteerRefused => "steer_refused",
            Self::StaleRun => "stale_run",
            Self::IdempotencyConflict => "idempotency_conflict",
            Self::QueueRevisionMismatch => "queue_revision_mismatch",
            Self::NotQueued => "not_queued",
            Self::ThreadRunning => "thread_running",
            Self::ResendHeld => "resend_held",
            Self::ChildBudget => "child_budget",
            Self::PayloadTooLarge => "payload_too_large",
            Self::InvalidRequest => "invalid_request",
            Self::InvalidParams => "invalid_params",
            Self::NotesChanged => "notes_changed",
            Self::NotAvailable => "not_available",
            Self::RestartRequired => "restart_required",
            Self::ProviderNotFound => "provider_not_found",
            Self::InstanceExists => "instance_exists",
            Self::McpServerNotFound => "mcp_server_not_found",
            Self::SkillNotFound => "skill_not_found",
            Self::DriverUnavailable => "driver_unavailable",
            Self::MachineNotFound => "machine_not_found",
            Self::IdentityChanged => "identity_changed",
            Self::PhonesNotSaved => "phones_not_saved",
            Self::PhonesNotRevokedAtNode => "phones_not_revoked_at_node",
            Self::PhonesFull => "phones_full",
            Self::SearchBusy => "search_busy",
            Self::AlreadyAnswered => "already_answered",
            Self::PairingNotFound => "pairing_not_found",
            Self::ScheduledTaskNotFound => "scheduled_task_not_found",
            Self::ScheduledTaskBusy => "scheduled_task_busy",
            Self::InviteAlreadyCreated => "invite_already_created",
            Self::UnknownOutcome => "unknown_outcome",
            Self::HandoffPending => "handoff_pending",
            Self::PartlyMoved => "partly_moved",
            Self::WorkspaceNotResponding => "workspace_not_responding",
            Self::BrainFenced => "brain_fenced",
            Self::Internal => "internal",
        }
    }

    /// v1 `FAILURE_CLASSES` code for the literal (`envelope.ts`): thread_not_found ->
    /// not_found, not_allowed -> permission_denied, conflicts -> conflict, budgets ->
    /// resource_exhausted, invalid input -> invalid_request.
    pub fn code(self) -> AgentSurfaceErrorCode {
        match self {
            Self::ThreadNotFound
            | Self::ProjectNotFound
            | Self::RequestNotFound
            | Self::BotNotFound
            | Self::AttachmentNotFound
            | Self::AttachmentNotUploaded
            | Self::ProviderNotFound
            | Self::McpServerNotFound
            | Self::SkillNotFound
            | Self::MachineNotFound
            | Self::PairingNotFound
            | Self::ScheduledTaskNotFound => AgentSurfaceErrorCode::NotFound,
            Self::NotAllowed
            | Self::RuntimeModeEscalationDenied
            | Self::InteractionModeEscalationDenied
            | Self::CrossContextCapabilityDenied
            | Self::ReadOnlyWorkerParentOnly
            | Self::CapabilityDenied => AgentSurfaceErrorCode::PermissionDenied,
            Self::SteerRefused | Self::RunNotFound | Self::NoActiveRun | Self::BrainFenced => {
                AgentSurfaceErrorCode::FailedPrecondition
            }
            Self::ThreadRunning | Self::ResendHeld => AgentSurfaceErrorCode::FailedPrecondition,
            Self::IdempotencyConflict
            | Self::InstanceExists
            | Self::QueueRevisionMismatch
            | Self::NotQueued
            | Self::StaleRun
            | Self::NotesChanged
            | Self::IdentityChanged
            | Self::HandoffPending
            | Self::PartlyMoved
            | Self::AlreadyAnswered
            | Self::ScheduledTaskBusy
            | Self::InviteAlreadyCreated => AgentSurfaceErrorCode::Conflict,
            Self::ChildBudget | Self::PhonesFull | Self::SearchBusy => {
                AgentSurfaceErrorCode::ResourceExhausted
            }
            Self::PayloadTooLarge | Self::InvalidRequest | Self::InvalidParams => {
                AgentSurfaceErrorCode::InvalidRequest
            }
            Self::NotAvailable => AgentSurfaceErrorCode::Unavailable,
            Self::PhonesNotRevokedAtNode | Self::WorkspaceNotResponding => {
                AgentSurfaceErrorCode::Unavailable
            }
            Self::RestartRequired | Self::DriverUnavailable => {
                AgentSurfaceErrorCode::FailedPrecondition
            }
            Self::UnknownOutcome => AgentSurfaceErrorCode::UnknownOutcome,
            Self::Internal | Self::PhonesNotSaved => AgentSurfaceErrorCode::Internal,
        }
    }

    /// True only when repeating cannot duplicate an effect and may succeed later.
    pub fn retryable(self) -> bool {
        matches!(
            self,
            Self::ChildBudget
                | Self::QueueRevisionMismatch
                | Self::PartlyMoved
                | Self::PhonesNotRevokedAtNode
                | Self::SearchBusy
                | Self::ScheduledTaskBusy
                | Self::WorkspaceNotResponding
        )
    }
}

pub fn command_error(reason: Reason, message: impl Into<String>) -> CommandError {
    CommandError {
        code: reason.code(),
        reason: reason.as_str().to_owned(),
        message: message.into(),
        retryable: reason.retryable(),
        details: None,
    }
}

/// True for the frames that are commands (they carry a `clientRequestId`).
pub fn is_command(frame: &Command) -> bool {
    frame.client_request_id().is_some()
}
