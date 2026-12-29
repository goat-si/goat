use super::*;

/// Answer to a turn start.
#[cfg(test)]
mod constructor_default_tests {
    use super::*;
    use goat2_contracts::{
        ModelSelection, ProviderInstanceId, ProviderInteractionMode, RuntimeMode,
    };

    fn model() -> ModelSelection {
        ModelSelection {
            instance_id: ProviderInstanceId::from("fake"),
            model: "fake-model".into(),
            options: None,
        }
    }

    /// Tests across the engine crates build on these defaults: a change here changes what they
    /// start, so it must be deliberate.
    #[test]
    fn session_spec_and_turn_settings_defaults() {
        let engine = EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("fake"),
            model_selection: model(),
            runtime_mode: RuntimeMode::FullAccess,
            cwd: "/tmp".into(),
        };
        let mcp = McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "token".into(),
        };
        let spec = SessionSpec::new(ThreadId::from("t"), engine.clone(), mcp.clone());
        assert_eq!(spec.thread_id, ThreadId::from("t"));
        assert_eq!(spec.engine, engine);
        assert_eq!(spec.mcp, mcp);
        assert_eq!(spec.provider_catalog_epoch, 0);
        assert_eq!(spec.resume, None);
        assert_eq!((spec.host_generation, spec.process_generation), (1, 1));
        assert_eq!(spec.instructions, None);
        assert!(spec.instance.is_none());
        assert!(spec.external_mcp_servers.is_empty());
        assert_eq!(spec.native_subagent_limit, None);
        assert!(spec.skills == SessionSkills::default());

        let spec = spec
            .with_generations(3, 7)
            .with_native_subagent_limit(Some(0));
        assert_eq!((spec.host_generation, spec.process_generation), (3, 7));
        assert_eq!(spec.native_subagent_limit, Some(0));

        let settings = TurnSettings::new(model(), RuntimeMode::ApprovalRequired);
        assert_eq!(
            settings,
            TurnSettings {
                model_selection: model(),
                runtime_mode: RuntimeMode::ApprovalRequired,
                interaction_mode: ProviderInteractionMode::Default,
                run_id: None,
            }
        );
        let run = RunId::from("run-1");
        let settings = settings
            .with_interaction_mode(ProviderInteractionMode::Plan)
            .with_run_id(Some(run.clone()));
        assert_eq!(settings.interaction_mode, ProviderInteractionMode::Plan);
        assert_eq!(settings.run_id, Some(run));
    }
}

/// Answer to a turn start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnStartResult {
    /// The engine accepted the turn (Codex `turn/start` response).
    Accepted { turn_id: String },
    /// Refused before anything ran, such as a start onto a native turn GOAT never owned
    /// (v1 `CodexTurnStartGuard.ts:113-172`). Fails closed: nothing is re-sent.
    RefusedUnowned { reason: String },
    /// Refused before anything ran for another stated reason.
    Declined { reason: String },
    /// No answer; the turn may or may not have reached the engine.
    Unknown { reason: String },
}

/// Answer to a steer into the running turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteerResult {
    Accepted,
    /// The engine declined after admission; the host re-queues the input as a followup with
    /// the same inputId (v1 `EffectWorker.ts:310-360`).
    Declined {
        reason: String,
    },
    /// The running turn is not one GOAT owns; fails closed.
    RefusedUnowned {
        reason: String,
    },
    Unknown {
        reason: String,
    },
}

/// What became of a message [crate::EngineSession::interject_withdraw] was asked to take back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterjectWithdrawal {
    /// The model never saw it. No [EngineEvent::SteerUpdated] follows.
    Withdrawn,
    /// A model step took it first: it stays part of the turn.
    AlreadyConsumed,
    /// This engine cannot take a message back.
    Unsupported,
}

/// The id of a message sent into a running turn, for as long as the message exists: the first of the
/// inputs one [crate::EngineSession::steer] carried names all of them.
pub fn interject_id(first_input: &goat2_contracts::InputId) -> String {
    format!("interject:{first_input}")
}

/// How an accepted steer settled (v1 `steer.updated` status `completed | cancelled`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteerStatus {
    /// The engine read the steer into the turn.
    Completed,
    /// Accepted earlier but never ran: cancelled, discarded or refused by the engine, or left
    /// unread when the turn ended.
    Cancelled { reason: String },
}

/// How a turn ended, as the engine reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    Done,
    Failed { reason: String },
    Interrupted,
}

/// Decision for an engine request (approval or question).
#[derive(Debug, Clone, PartialEq)]
pub struct RequestAnswer {
    pub outcome: goat2_contracts::RequestOutcome,
    pub text: Option<String>,
    pub answers: Option<serde_json::Map<String, serde_json::Value>>,
}

/// Events from a running engine process, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    /// ACP's complete replacement of a live provider command and skill inventory.
    ProviderCatalog {
        instance_id: ProviderInstanceId,
        session_id: String,
        config_epoch: u64,
        slash_commands: Vec<goat2_contracts::ServerProviderSlashCommand>,
        skills: Vec<goat2_contracts::ServerProviderSkill>,
    },
    /// The provider's session-level goal changed, independently of any turn. None clears it.
    GoalUpdated {
        goal: Option<goat2_contracts::ProviderGoal>,
    },
    /// The engine's own predicted next prompt for the person, sent after the turn named by
    /// `turn_id` finished (Claude `prompt_suggestion`, only when the session asked for them,
    /// [crate::SessionSpec::prompt_suggestions]). Never stored by the driver; the host filters it
    /// and shows it only while that turn's run is still the thread's last one.
    PromptSuggestion { turn_id: String, text: String },
    /// Assistant text shorthand for ContentDelta with AssistantText. Never stored.
    TextDelta {
        turn_id: String,
        item_id: ItemId,
        text: String,
    },
    /// Streaming text for an unfinished item of the given kind. Never stored.
    /// Reasoning deltas use the reasoning item id, followed by ItemCompleted with that id.
    ContentDelta {
        turn_id: String,
        item_id: ItemId,
        stream_kind: goat2_contracts::ContentStreamKind,
        text: String,
    },
    /// A tool item started and is still running (status `running`, body without output): Codex
    /// `item/started`, Claude `tool_use`, ACP `tool_call` pending. Never stored. Contract for the
    /// forwarding host (P3-R builds it; lane B emits this from Codex `item/started`; until then the host
    /// drops it): show it live as `HostFrame::ItemStarted` until [EngineEvent::ItemCompleted] with the same
    /// item id supersedes it. Output streams as [EngineEvent::ContentDelta] (`command_output`).
    /// An `assistant_message` comes here only when the engine already knows that it is commentary or
    /// a partial answer (Codex): it shows no row, and a bot thread leaves its live text out.
    ItemStarted {
        turn_id: String,
        item: Box<TurnItem>,
    },
    /// A finished item.
    ItemCompleted {
        turn_id: String,
        item: Box<TurnItem>,
        locator: Option<EngineItemLocator>,
    },
    /// The engine needs a person (approval, question, sign-in). `key` is the driver's own
    /// handle used to answer it. It belongs to the running turn named by `turn_id`: the host
    /// declines (`answer_request(key, Decline)`) one that names another turn or arrives while
    /// no turn runs. Work outside a turn uses [EngineEvent::SessionRequestOpened].
    RequestOpened {
        turn_id: String,
        key: String,
        item_id: Option<ItemId>,
        kind: RequestKind,
        summary: String,
        /// The waiting TurnItem v1 emits for this request (`approval_request` with requestKind,
        /// prompt, reason, options; `user_input_request` with questions), so the UI can render
        /// the choices (v1 `CodexAdapterV2.ts:3576-3777`). The host records it in the timeline.
        item: Option<Box<TurnItem>>,
    },
    /// The engine resolved or withdrew a request by itself.
    RequestClosed { key: String },
    /// A request the engine raised outside any GOAT-started turn: a background subagent's
    /// approval (Muse, v1 `provider-muse adapter.ts:1053-1069`, `subagentOrigin`) or an extension
    /// dialog (Pi, v1 `provider-pi adapter.ts:1693-1700` session-scoped `extension_ui_request`, handled at `:1991-1993`). It is explicit, so a late in-turn
    /// `RequestOpened` with a stale `turn_id` never becomes one by accident.
    ///
    /// The host files it on the thread with no run (`run_id` None). It counts in
    /// `card.openAsks` and reaches the inbox like any open request, so the person sees it. It
    /// lives until the person answers it (`answer_request(key, ..)`), the engine closes it
    /// (`RequestClosed`), or the session ends. Keys follow the sign-in rules: one request per
    /// key, each key answered at most once per session. Sent by Muse and Pi; OpenCode only for
    /// its background turns; never by Codex or Claude.
    /// The host files the waiting `item` inline in `request.opened.item` (there is no run for
    /// an `item.completed`); a card past the store's line limit is left out and the summary
    /// alone is filed. An open runless request keeps its session from the idle stop. A key the
    /// host has settled is ignored when repeated; a request the host could not record is
    /// declined at once.
    SessionRequestOpened {
        key: String,
        item_id: Option<ItemId>,
        kind: RequestKind,
        summary: String,
        item: Option<Box<TurnItem>>,
    },
    /// The engine finished background work and holds a turn of its own that it wants to run
    /// (v1 wake offers: `provider-muse adapter.ts:1308-1334`, `wakeOffers.ts:9-35`,
    /// `provider-core ProviderContinuationRequests.ts:15-59`). The host records it like a child
    /// wake: `input.accepted { from: system, text, clientRequestId: "continuation:<key>" }`,
    /// shown in the timeline as a quiet system line, not as a person's message. It runs through
    /// the normal queue when the thread is free, started with [EngineSession::start_continuation].
    /// A later `ContinuationRequested` for the thread replaces a pending one (the earlier input
    /// is cancelled while still queued). That is GOAT 2's rule: v1's queue keeps distinct offers
    /// and replaces only one with the same key. Sent by Muse and Pi; OpenCode
    /// only for its background turns. A continuation still queued when its session ends (or the
    /// host restarts) is dropped, never sent as a fresh prompt.
    ContinuationRequested {
        key: String,
        text: String,
        /// The background work whose end the engine continues from, when it names one. The host
        /// keeps it on the continuation's `input.accepted`.
        trigger: Option<Box<goat2_contracts::ContinuationTrigger>>,
    },
    /// The engine withdrew a pending continuation it no longer holds: the host cancels its input
    /// while still queued; once its run has started this is ignored. A GOAT 2 event: v1 Muse
    /// drops a held wake when it is consumed, fails or its session closes, and v1 OpenCode keeps
    /// a wake it already offered (`backgroundTurns.ts:215-221`); here a driver says so explicitly.
    ContinuationWithdrawn { key: String },
    /// The engine needs the person to sign in (Antigravity authorization URL, ACP authenticate,
    /// Claude "not logged in"). The host records it as `request.opened` kind `signin` on the run
    /// named by `turn_id` when there is one.
    AuthRequired {
        /// Engine handle answered through `answer_request` with Accept or Decline when the
        /// person resolves sign-in (v1 ACP URL elicitation: provider-acp/src/server/adapter.ts:5329-5362).
        /// Unique per engine request within a session: the host answers each key at most once,
        /// gives a key at most one sign-in request, and ignores later events naming a key it
        /// already answered.
        key: Option<String>,
        turn_id: Option<String>,
        url: Option<String>,
        message: String,
    },
    /// The engine hit a provider usage limit (Codex `usageLimitExceeded` only: a Codex rate limit
    /// is a provider retry; Claude `rate_limit_event` rejected / `rate_limit` / HTTP 429,
    /// Pi/helper `usage_limit`). The host opens a thread-level `RequestKind::UsageLimit` request
    /// (`runId` null, `expiresAt` = normalized `reset_at` when known, else the host's next look)
    /// and withdraws it (`RequestOutcome::Withdrawn`) when the limit clears.
    UsageLimited {
        turn_id: Option<String>,
        message: String,
        reset_at: Option<String>,
    },
    /// Cumulative and last-turn usage reported by the engine. Cost is present only when
    /// reported by the engine; the host never estimates it.
    TokenUsage {
        turn_id: Option<String>,
        usage: goat2_contracts::ThreadTokenUsageSnapshot,
    },
    /// The provider account's rate limits (Codex account/rateLimits/read at open, then
    /// account/rateLimits/updated, merged like v1 mergeCodexRateLimits). Session-level: taken
    /// whether or not a turn runs, never tied to one. The host keeps the latest per provider
    /// instance and account in memory only (never stored) and shows it with the providers list
    /// without the account id. Drivers that have no rate limits never send it.
    ProviderUsage {
        usage: goat2_contracts::ProviderUsageSnapshot,
    },
    /// [Self::ProviderUsage] from a session whose model requests do not go to the provider's own
    /// service (Codex routed through OpenCodex or a gateway), so the account's limits do not gate
    /// it: `usage` is what to show for the instance instead (unavailable, naming the route). The
    /// host shows it over any account limits another session reports while this session lives,
    /// and drops it when the session ends. Never stored.
    ProviderUsageRouted {
        usage: goat2_contracts::ProviderUsageSnapshot,
    },
    /// What a provider error said about the account behind this session: status, a known code and a
    /// reset, never provider text. Session-level, sent beside [Self::UsageLimited] and for refused,
    /// revoked or unpaid accounts. The host keeps the account's health from it.
    AccountSignal { signal: crate::AccountSignal },
    /// Progress of an engine-native subagent or workflow (Claude `task_*`, ACP `subagent_update`),
    /// also after the turn that started it ended. Not stored: the host sends it live
    /// (`thread_live_work`) until a terminal status, and the finished work arrives as
    /// `ItemCompleted` with `TurnItemBody::Subagent`, whose `workflow` the driver fills itself.
    SubagentUpdate {
        turn_id: Option<String>,
        subagent_id: String,
        /// v1 subagent status values.
        status: TurnItemStatus,
        title: Option<String>,
        progress: Option<String>,
        /// What else the driver knows. None changes nothing the host already shows.
        detail: Option<Box<SubagentUpdateDetail>>,
    },
    /// A steer the driver already answered `Accepted` settled later (v1 provider event
    /// `steer.updated`, `ProviderAdapter.ts:149-157`; Claude `command_lifecycle`, Pi). An
    /// accepted steer is v1 `pending` until the engine reads it. Not stored as such; the host
    /// decides what a cancelled steer means for its inputs.
    ///
    /// Contract: every driver that can accept a steer (`SteerResult::Accepted`: Claude, Pi,
    /// OpenCode, Codex, ACP `steers_with_prompt`) reports `SteerUpdated` `Completed` when the
    /// engine actually consumes the steer, or `Cancelled` for any steer left unread before that
    /// turn's `TurnFinished`. The host reads events in order, so a completion or cancel lands
    /// while its run is still active; one after `TurnFinished` is ignored. An accepted steer with
    /// no `SteerUpdated` by `TurnFinished` is never silently marked read — the host holds it
    /// behind a grouped resend request so it is not lost across restarts.
    SteerUpdated {
        turn_id: String,
        input_ids: Vec<InputId>,
        status: SteerStatus,
    },
    /// The turn GOAT started for `run_id` is running in the engine. Sent once per such turn by a
    /// driver whose [EngineSession::reports_turn_started] is true, for a `start_turn` that
    /// carried a `run_id`, as soon as the driver knows the turn is GOAT's and running. It comes
    /// before that turn's first item, request (also one the driver answers itself), delta or
    /// subagent update. It can arrive before `start_turn` returns. A turn that ends without
    /// having run (stopped first, or failed before it started) can get its `TurnFinished` with
    /// no `TurnStarted`. Never sent for a turn the driver did not start for GOAT (a turn it
    /// waited on before starting, a native or foreign turn) or for a turn GOAT is stopping (also
    /// one stopped before the engine answered its start).
    ///
    /// The agent's GOAT calls travel to the host on their own connection, so one can reach the
    /// host just before this event. A host that binds calls to the run named here holds a call
    /// that arrives while a start is in flight: an `Accepted` answer alone is no permission to
    /// bind (keep holding, bounded, until this event or the turn's `TurnFinished`); a
    /// `Declined`, `RefusedUnowned` or `Unknown` answer means refuse.
    TurnStarted { run_id: RunId, turn: EngineTurnRef },
    /// The engine is retrying its provider for the running turn after `failure` (Codex `error`
    /// with `willRetry`, v1 `CodexAdapterV2.ts:4121`; Claude `system/api_retry`, v1
    /// `ClaudeAdapterV2.ts:7119` @ 916b5ccc1b2). Sent for each attempt; the turn keeps running.
    /// The engine's next model output (text, reasoning, an item) means it recovered; a failed
    /// turn ends with `TurnFinished` as usual. The host shows the wait and stops the turn when its
    /// own per-cause budget runs out. `failure.message` is redacted like any engine text.
    ProviderRetry {
        turn_id: String,
        failure: goat2_contracts::ProviderFailure,
        retry: goat2_contracts::ProviderRetry,
    },
    /// The running turn waits on a tool call that is not an item of its own (Codex `sleep`,
    /// which ends early when input arrives): `waiting` true when it starts, false when it ends.
    /// Live only, never stored or shown. The host counts a started one as in flight, like a
    /// running tool item, so the model's silence notice stays off while the turn waits on it;
    /// both are signs of life of the turn. Drivers whose tools are all items never send it.
    ToolWait {
        turn_id: String,
        item_id: ItemId,
        waiting: bool,
    },
    TurnFinished {
        turn_id: String,
        outcome: TurnOutcome,
    },
    /// Layer-1 runtime capability probe: reports whether this engine session has native
    /// Code Mode enabled (e.g. Codex `config/read` `features.code_mode`, ACP `initialize`
    /// `agentCapabilities._meta`), anchored to the session's `(thread_id, process_generation)`.
    NativeCodeModeDetected {
        has_native_code_mode: bool,
        source: String,
    },
    /// A queued run start is waiting behind an active native turn, or that wait ended (`hold: None`).
    StartHoldChanged {
        run_id: RunId,
        hold: Option<goat2_contracts::RunStartHold>,
    },
    /// The process ended. Nothing more follows.
    Exited { reason: String },
}

/// Engine error outside turn results (start, resume, transport).
///
/// A message never carries a prompt, model output or a secret; provider detail is redacted or
/// goes to the host's diagnostics log. `Refused`'s message is fixed, value-free text. New
/// variants may be added, so a match keeps a wildcard arm.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum EngineError {
    #[error("engine unavailable: {0}")]
    Unavailable(String),
    #[error("engine start failed: {0}")]
    StartFailed(String),
    #[error("engine transport failed: {0}")]
    Transport(String),
    /// The driver does not support this operation (see its capabilities).
    #[error("not supported by this engine: {0}")]
    Unsupported(String),
    /// The driver supports the operation but declines it under the thread's current settings
    /// (Pi's terminal UI for a thread that is not on full access). The message is fixed,
    /// value-free text the person is shown and can act on.
    #[error("not allowed by this engine: {0}")]
    NotAllowed(String),
    /// The provider refused the request for a reason a retry cannot fix (v1's non-retryable
    /// auth, permission and quota failures). A driver returns it only on positive evidence: an
    /// error code or exit status the provider documents, never a guess from stderr text;
    /// anything unclassified stays `Transport` or `StartFailed`. Callers stop retrying on it.
    #[error("refused by the provider: {message}")]
    Refused {
        reason: RefusalReason,
        message: String,
    },
    /// The answer could not satisfy the required output schema
    /// ([crate::SCHEMA_ENFORCEMENT_FAILED]). The driver already used its retries
    /// ([crate::retry_schema_failures]), so callers do not add their own. Fixed, value-free text.
    #[error("the answer did not match its schema: {message}")]
    SchemaEnforcement { message: String },
}

/// Why a provider refused a request for good ([EngineError::Refused]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RefusalReason {
    /// Not signed in, or the sign-in is no longer valid.
    Auth,
    /// Signed in, but not allowed (the account or the organisation forbids it).
    Permission,
    /// A usage or rate limit that waiting a few seconds does not lift.
    Quota,
    /// The provider's content policy ([crate::is_policy_refusal]).
    Policy,
}

/// A started engine process for one thread.
pub struct EngineHandle {
    pub session: Box<dyn EngineSession>,
    pub events: mpsc::UnboundedReceiver<EngineEvent>,
    /// The engine's session pointer (Codex threadId), written to the card as `engineRef`.
    pub engine_ref: EngineRef,
}

impl std::fmt::Debug for EngineHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineHandle")
            .field("engine_ref", &self.engine_ref)
            .finish_non_exhaustive()
    }
}

/// The structured part of an [EngineEvent::SubagentUpdate]. A field left None keeps the value an
/// earlier update of the same subagent gave.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SubagentUpdateDetail {
    /// The task that started this one.
    pub parent_task_id: Option<String>,
    /// The workflow this task runs, whole: it replaces the one before it.
    pub workflow: Option<goat2_contracts::WorkflowRunSnapshot>,
    pub last_tool_name: Option<String>,
    pub last_tool_summary: Option<String>,
    pub tokens: Option<u64>,
    pub tool_calls: Option<u32>,
    pub duration_ms: Option<u64>,
    pub transcript_path: Option<String>,
}

/// G25 2C: one native subagent's run as its driver read it (EngineSession::read_subagent_detail).
#[derive(Debug, Clone, PartialEq)]
pub struct SubagentDetail {
    /// The child's steps (reply-only, C5-40).
    pub activity: goat2_contracts::SubagentActivity,
    /// The child's final answer, redacted.
    pub result: Option<String>,
    /// The child's model (the contract's one-line name rule).
    pub model: Option<String>,
    /// First to last step.
    pub duration_ms: Option<u64>,
}

/// Inventories discovered for one provider instance in a working directory.
/// `None` means the field was not requested, not an empty inventory.
#[derive(Debug, Clone)]
pub struct WorkspaceProbeResult {
    pub slash_commands: Option<Vec<goat2_contracts::ServerProviderSlashCommand>>,
    pub slash_commands_pending: bool,
    pub skills: Option<Vec<goat2_contracts::ServerProviderSkill>>,
    pub checked_at: String,
}

/// P0-01.8 (GOAT 1 #3973): authorizes one provider write that carries GOAT memory (a session's
/// instructions with `<goat_memory>`, a turn input with `<recalled_memories>`). The engine calls
/// [SendGate::acquire] at the place that really writes to the provider (after its own queues and
/// locks), holds the permit across that write and its flush only, and drops it before it awaits
/// any reply. A refusal is known to have sent nothing: the engine answers with
/// [SEND_REFUSED_MEMORY_WITHDRAWN] ([TurnStartResult::Declined] for a turn,
/// [EngineError::NotAllowed] for a start) and never retries the write on its own.
#[async_trait]
pub trait SendGate: Send + Sync {
    async fn acquire(&self) -> Result<SendPermit, SendRefused>;
}

/// Held across one provider write ([SendGate::acquire]); dropping it lets a waiting memory pause
/// go on.
pub struct SendPermit {
    _guard: Box<dyn std::any::Any + Send + Sync>,
}

impl SendPermit {
    pub fn new<G: Send + Sync + 'static>(guard: G) -> Self {
        Self {
            _guard: Box::new(guard),
        }
    }
}

impl std::fmt::Debug for SendPermit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SendPermit")
    }
}

/// [SendGate::acquire] refused the write: nothing was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendRefused;

/// The reason (in [TurnStartResult::Declined] and [EngineError::NotAllowed]) of a write a
/// [SendGate] refused because memory was turned off or the thread's memory ceiling changed after
/// the host gathered it. Nothing reached the provider; the host may send again without memory.
pub const SEND_REFUSED_MEMORY_WITHDRAWN: &str =
    "memory was turned off before this reached the provider; nothing was sent";

/// Whether an answer is a [SendGate] refusal ([SEND_REFUSED_MEMORY_WITHDRAWN]).
pub fn is_send_refused(reason: &str) -> bool {
    reason == SEND_REFUSED_MEMORY_WITHDRAWN
}
