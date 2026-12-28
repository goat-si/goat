//! Run, request, and notification events.

use super::*;

/// `provider.switched`: a started thread moves to another provider instance through a context
/// handoff (G16; v1 `thread.provider-switched` and `ContextHandoffService.prepareProviderHandoff`
/// @ 916b5ccc1b2). Written as a `v` [crate::limits::PROVIDER_SWITCHED_LINE_VERSION] line, a fence a
/// reader that does not fold the move already honours: it stops reading the thread there
/// (unsupported line) instead of skipping it and folding the next `run.started`, whose engine ref
/// belongs to the new instance, under the old one. A thread that never started changes instance
/// through `thread.changed` (G9) and never through this event.
///
/// Host rules: write it only when both drivers report `supportsProviderSwitchingViaHandoff`.
/// Store validation (lane A, refused as an invalid event otherwise): the thread has started (an
/// input, a run or an engine ref, so a native fork can move; goat2 0c0e297e55a); `from` fields
/// equal the card's current engine; `providerInstanceId` differs from the card's and comes with its
/// `modelSelection`; nothing is in flight (no active run, pending steer, starting input, open
/// steer or resend hold, open engine request outside a run, or other pending handoff). Queued
/// inputs stay queued and go to the new instance.
///
/// Fold: `card.engine.providerInstanceId` and `modelSelection` follow the move, `card.engineRef`
/// clears (the old native session never resumes; the next `run.started` records the new one), and
/// [Fold::pending_handoff] holds the move until the handoff item settles (see there).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSwitched {
    pub context_handoff_id: crate::ids::ContextHandoffId,
    /// The instance the thread moves to.
    pub provider_instance_id: ProviderInstanceId,
    /// Its model selection from this move on.
    pub model_selection: ModelSelection,
    pub from_provider_instance_id: ProviderInstanceId,
    pub from_model_selection: ModelSelection,
    pub strategy: crate::turn_item::HandoffStrategy,
}

/// A provider move whose handoff has not settled (G16). Set by `provider.switched`; cleared by
/// an `item.completed` whose body is a `handoff` with the same `contextHandoffId` and
/// `handoffStatus` `ready` or `failed` (a handoff item with another id only updates its own
/// item). A failed
/// handoff does not undo the move. It survives a restart as durable intent: the store never
/// settles it; the host finds it through [crate::ThreadCard::handoff_pending] and delivers it with
/// the next run on the new instance (or writes the item `failed` in that run).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PendingHandoff {
    pub context_handoff_id: crate::ids::ContextHandoffId,
    pub from_provider_instance_id: ProviderInstanceId,
    pub from_model_selection: ModelSelection,
    pub to_provider_instance_id: ProviderInstanceId,
    pub strategy: crate::turn_item::HandoffStrategy,
    /// The `provider.switched` line's `at`.
    pub at: String,
}

/// `run.started`: written to disk before anything is sent to the engine (send boundary).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunStarted {
    pub run_id: RunId,
    pub input_ids: Vec<InputId>,
    /// Host generation; outputs from older generations are dropped.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub generation: u64,
    pub engine_ref: Option<EngineRef>,
}

/// The engine's own id for an accepted turn (Codex `turn/start` response `turnId`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineTurnRef {
    pub driver: EngineDriver,
    pub id: String,
}

/// `run.accepted`: the engine acknowledged the turn. On restart, a run with `run.accepted` or
/// any item/request settles as `interrupted`; a run with only `run.started` settles as
/// `unknown` and is never re-sent automatically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunAccepted {
    pub run_id: RunId,
    /// The engine's own id for the turn. Absent when the run has no engine turn: history imported
    /// from GOAT 1 is engine-less (#5518). A line that spells it `null` reads as absent, the same
    /// as `run.started`'s `engineRef`, so one such line never makes a whole thread unreadable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub engine_turn_ref: Option<EngineTurnRef>,
    /// What this run's reply runs on, written by a host with the bot model policy on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub actual_execution: Option<Box<crate::ActualExecution>>,
}

/// Engine location of an item: `(turnId, itemId)` inside the engine's own record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineItemLocator {
    pub turn_id: String,
    pub item_id: String,
}

/// `item.completed`: a finished item. User messages and final assistant text are copied;
/// tool calls keep name, summary and engine locator only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ItemCompleted {
    pub run_id: RunId,
    /// The item; its `id` is the itemId.
    pub item: TurnItem,
    pub engine_locator: Option<EngineItemLocator>,
    /// Set when a body above [crate::limits::BLOB_THRESHOLD_BYTES] moved to `blobs/`; the item
    /// keeps only the start of it.
    ///
    /// On a `command_execution` or `dynamic_tool` item it holds the tool's output instead (owner
    /// 2026-12-01), which the line omits (`outputOmitted: true`): redacted with the shared secret
    /// ruleset, then cut to at most [crate::limits::TOOL_OUTPUT_BLOB_MAX_BYTES] at a UTF-8
    /// character boundary, so the cut never leaves part of a secret (it may cut through a
    /// replacement marker) or of a character. The ruleset reads
    /// the whole output; one over [crate::limits::TOOL_OUTPUT_READ_MAX_BYTES] is not kept (no blob,
    /// `outputOmitted` stays). A command's blob is the output text and keeps its END: a cut one
    /// starts with [crate::limits::TOOL_OUTPUT_EARLIER_MARKER] followed by the tail, from a line
    /// start when one is near. A dynamic tool's blob is one JSON value and keeps its START: the
    /// output as compact JSON, or, when that was cut, a JSON string (a
    /// string output's start, or the start of any other value's compact JSON text) ending with
    /// [crate::limits::TOOL_OUTPUT_TRUNCATED_MARKER]; a dynamic tool's string blob ending with it
    /// reads as cut (a real string output ending with the marker text cannot be told apart). An
    /// empty output (`""`, `null`) stays on the line and has no blob. Lines written before this
    /// have no blob for these items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blob: Option<BlobRef>,
    /// Set when the item was too large for its line even without that text or output (#7241): the
    /// line then keeps the start and end of each long text around a marker with the bytes left
    /// out, and the first entries of each long list. This blob holds the whole item as JSON, with
    /// what `blob` holds left out of it as on the line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub full_item: Option<BlobRef>,
}

impl ItemCompleted {
    /// A finished item as its writer hands it to the store, which sets the blob references.
    pub fn new(run_id: RunId, item: TurnItem, engine_locator: Option<EngineItemLocator>) -> Self {
        Self {
            run_id,
            item,
            engine_locator,
            blob: None,
            full_item: None,
        }
    }
}

/// One completed step recorded before a `goat_run` code cell paused for human approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CodeCellCompletedStep {
    pub step_index: u32,
    pub path: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub key: Option<String>,
}

/// Metadata attached to `request.opened` when a `goat_run` code cell blocks on human approval.
/// Never carries raw inline script; the redacted script body lives in an ephemeral host store
/// keyed by `scriptBlobId` and is purged as soon as the request resolves, cancels or expires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CodeCellApprovalMeta {
    pub cell_id: String,
    pub lineage_id: String,
    pub blocked_step: u32,
    pub blocked_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blocked_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blocked_args_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<CodeCellCompletedStep>>")]
    pub completed_steps: Vec<CodeCellCompletedStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub script_blob_id: Option<String>,
}

/// `request.opened`: a person is needed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RequestOpened {
    /// The answer is submitted as a new message after the original session has ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub response_mode: Option<RequestResponseMode>,
    /// Validated source questions that may reopen in message mode after a restart. Present only
    /// when the producer proved non-empty text and non-native-subagent origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub restart_questions: Option<Vec<crate::UserInputQuestion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resumed_after_restart: Option<bool>,
    /// Fold-only opening time, copied from the log line; absent in old caches means unknown.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::rfc3339_opt"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    #[schemars(with = "Option<String>")]
    pub opened_at: Option<String>,
    /// Exact approved app identity for computer-use approval and revoke audit records. P3-U writes
    /// the same card-approved name for both, and scans this field (never the clamped summary).
    /// Absent on other requests; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ComputerUseApp")]
    pub computer_use_app: Option<crate::ComputerUseApp>,
    pub request_id: RequestId,
    pub run_id: Option<RunId>,
    /// The approval/question item, when the request came from the engine.
    pub item_id: Option<ItemId>,
    pub kind: RequestKind,
    /// At most [crate::limits::NEEDS_YOU_SUMMARY_MAX_CHARS] characters.
    pub summary: String,
    /// What the person needs to know to decide (v1 `DecisionItem.context`), at most
    /// [crate::limits::REQUEST_CONTEXT_MAX_CHARS] characters.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::request_context"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "Option<String>", length(max = 4000))]
    pub context: Option<String>,
    /// Kind `decision`: the choices offered (v1 `goat_decision_request`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub options: Option<Vec<DecisionOption>>,
    /// Kind `decision`: the recommended option id. Silence never approves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub recommended: Option<String>,
    /// The waiting approval/question item itself, for a request with no run (`runId` null,
    /// from `EngineEvent::SessionRequestOpened`): it cannot be an `item.completed` line, which
    /// needs a run, so the request carries its own card, including a question's choices. A request
    /// inside a run references its item through `itemId` instead and leaves this unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub item: Option<Box<crate::TurnItem>>,
    /// Who asked; absent = `engine`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub origin: Option<RequestOrigin>,
    /// When the request expires unanswered, RFC 3339 UTC (v1 `DecisionItem.expiresAt`); the host
    /// then resolves it `expired`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::rfc3339_opt"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(
        with = "Option<String>",
        regex(
            pattern = r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]+)?(Z|[+-][0-9]{2}:[0-9]{2})$"
        )
    )]
    pub expires_at: Option<String>,
    /// Kind `secret` only, and required there (the store refuses a mismatch): what to ask for.
    /// Never the value: the answer travels in `answer_secret_request` and is never written here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub secret: Option<crate::RequestSecret>,
    /// Kind `handoff` only, and required there (the store refuses a mismatch): the tab or desktop
    /// held and what the person does there. Resolution outcomes: see [crate::handoff_request].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub handoff: Option<crate::RequestHandoff>,
    /// Code Mode (`goat_run`) approval metadata when a cell paused on a human approval gate.
    /// Never carries raw inline script; absent on other requests; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::CodeCellApprovalMeta")]
    pub code_cell_approval: Option<Box<CodeCellApprovalMeta>>,
}

impl RequestOpened {
    /// A request with only what every request has; a writer fills in the rest.
    pub fn new(
        request_id: RequestId,
        run_id: Option<RunId>,
        kind: RequestKind,
        summary: String,
    ) -> Self {
        Self {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            opened_at: None,
            computer_use_app: None,
            request_id,
            run_id,
            item_id: None,
            kind,
            summary,
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: None,
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        }
    }
}

crate::open_enum! {
    pub enum RequestResponseMode {
    Message => "message",
    /// Non-blocking ask: the agent keeps working while open, and the answer is delivered
    /// via steer when a run is active (or followup when idle).
    Async => "async",
    }
}

/// One choice of a `decision` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecisionOption {
    pub id: String,
    pub label: String,
    /// v1 `DecisionOption.consequence` (required).
    pub consequence: String,
}

crate::open_enum! {
    /// How a request ended. Approval outcomes are v1 `ProviderApprovalDecision` literals
    /// (`providerPolicy.ts`); `answered`, `decided`, `resend` and `dropped` are GOAT 2 kinds.
    pub enum RequestOutcome => RequestOutcomeKnown {
    Accept => "accept",
    AcceptForSession => "acceptForSession",
    AcceptAlways => "acceptAlways",
    Decline => "decline",
    /// Approval cancelled, or a question/decision withdrawn.
    Cancel => "cancel",
    Answered => "answered",
    /// `decision` request: the person picked `optionId`. A typed answer to a decision is
    /// `answered` with `text` and no `optionId`.
    Decided => "decided",
    /// `resend` request: send the unknown run again.
    Resend => "resend",
    /// `resend` request: drop the unknown run.
    Dropped => "dropped",
    /// The request's `expiresAt` passed unanswered (v1 DecisionInbox.ts:220-233). Silence never
    /// approves: an expired request decides nothing.
    Expired => "expired",
    /// Closed without a person's answer by the engine or the run's end, the asker withdrawing, or
    /// a usage limit clearing. A person's Cancel on a question or decision also lists as withdrawn
    /// in inbox history (v1 DecisionInbox.ts:366-373). The host writes `withdrawn` only for its
    /// own closes; the store's restart settlement keeps writing `cancel` with its restart text,
    /// which inbox history maps to withdrawn.
    Withdrawn => "withdrawn",
    /// `secret` request: the value was stored for the asking thread (v1 `secretStatus` `saved`;
    /// declined is `decline`, withdrawn with the run is `cancel`). The value itself is never logged.
    Saved => "saved",
    }
}

crate::open_enum! {
    /// Who opened a request (docs/structure/71 I-8). Absent on `request.opened` means `engine`.
    pub enum RequestOrigin => RequestOriginKnown {
    /// The engine asked (approval, question, sign-in) or the host did for the engine's run.
    Engine => "engine",
    /// An agent's own ask (`goat_ask`, `decision.request`), so inbox history and routing never
    /// guess from an id prefix or a null `runId`.
    Agent => "agent",
    }
}

/// `request.resolved`: the person's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RequestResolved {
    pub request_id: RequestId,
    pub outcome: RequestOutcome,
    /// `decision` request: the chosen option id; absent when the decision was answered in the
    /// answerer's own words (outcome `answered`, the words in `text`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub option_id: Option<String>,
    /// Free-text answer or note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub text: Option<String>,
    /// Structured answers by question id, for question requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub answers: Option<serde_json::Map<String, serde_json::Value>>,
}

crate::open_enum! {
    /// How a run ended.
    pub enum RunOutcome {
    /// v1 run status `completed`.
    Completed => "completed",
    Failed => "failed",
    Interrupted => "interrupted",
    /// Sent but not known to have reached the engine. Never re-sent automatically.
    KnownUnknown => "unknown",
    }
}

crate::open_enum! {
    /// Origin of an explicit stop; absent when it was not recorded.
    pub enum StoppedBy {
        Person => "person",
        /// Confirmed interruption of a persistent run at the person’s request.
        PersistencePause => "persistence_pause",
        Host => "host",
        Engine => "engine",
        /// The host stopped the run because its bot's tools were narrowed (v1 `task.cancelled`
        /// "Stopped: <name>'s tools changed", `channelBotToolRevocation.ts:7-48` @ 916b5ccc1b2).
        ToolsChanged => "tools_changed",
        /// The host stopped the run because its bot's effective capabilities narrowed.
        CapabilitiesChanged => "capabilities_changed",
    }
}

/// `run.finished`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunFinished {
    pub run_id: RunId,
    pub outcome: RunOutcome,
    /// Origin of a stop, present only for interrupted runs; omit when not recorded.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "StoppedBy")]
    #[ts(optional)]
    pub stopped_by: Option<StoppedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
    /// The run's last token usage snapshot (v1 run `tokenUsage`), when the engine reported one.
    /// Usage is never stored while a run is going (no progress lines), so a run the store
    /// settles after a host restart has none, and the card keeps its previous `contextUsage`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, as = "Option<crate::usage_schema::ThreadTokenUsageSnapshot>")]
    #[schemars(with = "Option<crate::usage_schema::ThreadTokenUsageSnapshot>")]
    pub token_usage: Option<Box<crate::ThreadTokenUsageSnapshot>>,
    /// A run that failed before anything was sent because its model cannot run: the one cause.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model_unavailable: Option<Box<crate::ModelUnavailable>>,
}

/// `child.started` (parent log).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChildStarted {
    pub child_thread_id: ThreadId,
    pub task: String,
    /// The parent's tool-call item that started the child.
    pub by_item_id: ItemId,
}

crate::open_enum! {
    /// Result status carried to the parent.
    pub enum ChildResultStatus {
    Completed => "completed",
    Failed => "failed",
    Interrupted => "interrupted",
    KnownUnknown => "unknown",
    /// The host restarted while the child ran.
    InterruptedByRestart => "interrupted_by_restart",
    /// The registered child round accepted no input before the host restarted.
    NotStarted => "not_started",
    }
}

/// `child.reported` (parent log): written before the parent's model is called.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChildReported {
    pub child_thread_id: ThreadId,
    pub child_run_id: Option<RunId>,
    pub status: ChildResultStatus,
    /// The child's final answer as is, at most [crate::limits::CHILD_SUMMARY_MAX_BYTES] bytes.
    pub summary: String,
    /// Where the result sits in the child's log.
    pub child_cursor: ThreadCursor,
}

crate::open_enum! {
    /// `user.notified` kind (MCP `send_to_user`).
    pub enum NotifyKind {
    Ack => "ack",
    Result => "result",
    /// A host notice about the person's work that is neither the message's receipt nor its
    /// answer (the watchdog's stall line, [UserNotified::stall]).
    Notice => "notice",
    }
}

/// `user.notified`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserNotified {
    pub run_id: Option<RunId>,
    pub kind: NotifyKind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source: Option<NotificationSource>,
    /// A stalled worker this notice is about (`source: "watchdog"`): the UI offers Stop
    /// (`work_stall_stop`) and Wait (`work_stall_wait`) on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub stall: Option<WorkStall>,
    /// The finished work this line reports, when the host wrote the line itself. Clients group and
    /// fold by it. A bot's own answer never carries it, so an answer is never folded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub work: Option<NotifiedWork>,
    /// The webhook delivery whose content this line posts. Its text is data from outside GOAT,
    /// never the bot's own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub webhook: Option<NotifiedWebhook>,
}

/// [UserNotified::webhook].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotifiedWebhook {
    /// The webhook routine, which is also the id of its endpoint.
    pub webhook_id: String,
    pub delivery_id: String,
    /// The service whose signature was verified on the delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub verified_service: Option<String>,
}

crate::open_enum! {
    /// What kind of work a [NotifiedWork] names.
    pub enum NotifiedWorkKind {
    /// A worker thread of the bot.
    Child => "child",
    /// A scheduled task.
    Schedule => "schedule",
    }
}

/// [UserNotified::work]. The whole report of a worker is in its `child.reported` line and its thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotifiedWork {
    pub kind: NotifiedWorkKind,
    /// The title as the line's text shows it.
    pub title: String,
    pub state: ChildResultStatus,
    /// The thread the work ran in: the same thread is the same work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub task_id: Option<String>,
}

/// [UserNotified::stall]: a bot's worker run with no progress for 20 minutes (GOAT 1
/// `channelWorkerStall.ts:6-43` @ 916b5ccc1b2). One notice per quiet stretch: its key is
/// `stall:<threadId>:<runId>:<lastActivityAt>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkStall {
    pub thread_id: ThreadId,
    pub run_id: RunId,
    /// The worker's last progress (RFC 3339): where the quiet stretch began.
    pub last_activity_at: String,
}
