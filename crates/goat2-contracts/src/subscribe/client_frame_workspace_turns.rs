//! `ClientFrame` variants: keepalive, input, fork, merge back, start, stop and queue control. Each part appends its variants and passes
//! them on; the last part calls `client_frame_enum!` in `subscribe.rs`, which declares the enum.

macro_rules! client_frame_workspace_turns {
    ($($variants:tt)*) => {
        client_frame_thread_lifecycle! {
            $($variants)*
            Pong {
                at: String,
            },
            /// Is this connection alive, and how far away is the host? Only on a connection that was
            /// granted [crate::CLIENT_PING_CAP]; answered at once by `client_pong` with the same `id`,
            /// ahead of queued frames. `clientTsMs` is the client's wall clock (diagnostics only).
            ClientPing {
                id: u32,
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64", range(max = 9007199254740991u64))]
                client_ts_ms: u64,
            },
            /// Put an input in a thread's mailbox. `mode` is the sender's request; `interrupt` only from
            /// the explicit "stop and send" button.
            SendInput {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// Mandatory for a pooled bot. Keep the original tuple across every retry.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional, as = "Option<crate::ExpectedPoolOwner>")]
                #[schemars(with = "crate::ExpectedPoolOwner")]
                expected_pool_owner: Option<Box<crate::ExpectedPoolOwner>>,
                text: String,
                #[serde(deserialize_with = "known_input_mode")]
                #[ts(as = "InputModeKnown")]
                #[schemars(with = "InputModeKnown")]
                mode: InputMode,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "known_attachments"
                )]
                /// Attachments to send with the text. One uploaded through `create_attachment_upload_url`
                /// (C5-36) is named by `{type, id: attachmentId, name, mimeType, sizeBytes}`; `blob` may be
                /// left out (the upload's answer carries it, and it must match if sent). The host resolves the bytes and metadata from its own
                /// record of that thread's upload by `id`, and refuses with `invalid_request` (fixed text): an
                /// attachment whose `type`, `name`, `mimeType`, `sizeBytes` or `blob` differ from what the
                /// upload answered; the same id twice in one input; more than
                /// [crate::limits::ATTACHMENTS_PER_INPUT_MAX] attachments; more than
                /// [crate::limits::ATTACHMENT_IMAGE_BYTES_PER_INPUT_MAX] image bytes (images and files whose MIME
                /// type is a supported image type, from the stored sizes). An id with no finished upload for that thread is
                /// `not_found` / `attachment_not_uploaded`. A client never picks a blob path, and checks the same
                /// limits before it sends.
                #[ts(optional, as = "Option<Vec<ChatAttachmentInput>>")]
                #[schemars(with = "Option<Vec<ChatAttachmentInput>>")]
                attachments: Option<Vec<ChatAttachment>>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "workspace_strategy_input"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::WorkspaceStrategy")]
                workspace_strategy: Option<crate::WorkspaceStrategy>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                context_records: Option<Vec<crate::ComposerContextRecord>>,
                /// This one reply runs on another model ([crate::ReplyModelOverride]); send it only to a
                /// host whose `host_status.botModelPolicy` (or hello capability
                /// [crate::BOT_MODEL_POLICY_CAPABILITY]) is on. A host with the policy off refuses it with
                /// `not_available`; one that cannot run it refuses with `CommandError.details` a
                /// [crate::ModelUnavailable]. The input never steers a running turn: it starts its own run.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[ts(as = "Option<crate::ReplyModelOverride>")]
                #[schemars(with = "Option<crate::ReplyModelOverride>")]
                model_override: Option<Box<crate::ReplyModelOverride>>,
                /// The message this input quotes. Send it only to a host with `host_status.quotedReply` (or
                /// hello capability [crate::QUOTED_REPLY_CAPABILITY]); an older host refuses the frame, and
                /// gets [crate::fallback_text] as `text` instead. Over a limit it is refused with
                /// `invalid_request`.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[ts(as = "Option<crate::QuotedMessage>")]
                #[schemars(with = "Option<crate::QuotedMessage>")]
                quoted_message: Option<Box<crate::QuotedMessage>>,
            },
            /// Fork an existing thread. An absent runId selects the latest stable boundary. The
            /// command_result returns the target in CommandValue.threadId. clientRequestId makes retries
            /// idempotent; changed arguments with the same key yield idempotency_conflict. Refusals include
            /// not_available, not_allowed and unknown_outcome.
            /// When parent is set, the fork is created as that thread's child with the same admission as
            /// thread.start children. This can also refuse with thread_not_found, child_budget or
            /// not_allowed (including the worker/depth limit). Reusing clientRequestId with a different,
            /// added or removed parent yields idempotency_conflict. Absent parent creates a top-level fork.
            /// A missing source also yields thread_not_found, including for a top-level fork.
            /// After the 30-second native fork deadline, unknown_outcome means the engine may still create
            /// a native thread late. No GOAT thread exists in that case; a same-key retry forks natively
            /// again, leaving the earlier engine-side thread orphaned.
            #[serde(deserialize_with = "closed_fork_thread")]
            #[schemars(extend("additionalProperties" = false))]
            ForkThread {
                /// Optional ceiling captured on the new fork.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::bot::BotSessionCapabilities")]
                capabilities: Option<crate::bot::BotSessionCapabilities>,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "fork_parent"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 256))]
                parent: Option<ThreadId>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "RunId")]
                run_id: Option<RunId>,
                /// At most 200 Unicode scalars; whitespace-only uses the default, otherwise preserved.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "fork_title"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(max = 200))]
                title: Option<String>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ForkWorktreeOptions")]
                worktree: Option<ForkWorktreeOptions>,
                /// The source thread's machine when it runs on another one: this host forwards the fork there
                /// and the fork is created on that machine (host status `remoteSideChatFork`; a host before it
                /// refuses the field).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Submit a fork's selected completed run to its direct origin as a system followup.
            /// An absent runId selects the latest stable run. Retries use clientRequestId;
            /// changing source, target or requested run with the same key conflicts.
            /// A clientRequestId is honoured for 7 days; after that it is a new request.
            /// Refusals include `not_allowed` for a source that is not a direct fork, a missing or
            /// mismatched origin epoch, different projects when both have one, or an archived target.
            /// Older forks without an epoch in `ForkedFrom` cannot merge back. A selected source run
            /// that is not completed yields `failed_precondition` / `run_not_completed`; a missing
            /// requested run yields `failed_precondition` / `run_not_found`, and a source that moved past
            /// the selection yields `conflict` / `stale_run`. Other reasons include `thread_not_found`,
            /// `idempotency_conflict`, `unknown_outcome` when durable keys or reservation fail, and
            /// `not_available` for a transient preparation failure after its reservation is released.
            /// MCP callers receive `failed_precondition` / `no_active_run` if their calling run is no
            /// longer active; this refusal is not stored and a retry may run again.
            /// Stored rejections (missing source or target, lineage, archived target, invalid run) replay
            /// for seven days with the same `clientRequestId`; after fixing the cause, such as unarchiving
            /// the target, use a fresh ID. Pass-through refusals (`run_not_completed`, `not_found`,
            /// `invalid_request`, `permission_denied`) are not stored and re-evaluate on retry.
            /// The summary can also yield `payload_too_large` or `invalid_request`.
            #[serde(deserialize_with = "closed_merge_back")]
            #[schemars(extend("additionalProperties" = false))]
            MergeBack {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(with = "String", length(min = 1, max = 256))]
                thread_id: ThreadId,
                #[schemars(with = "String", length(min = 1, max = 256))]
                target_thread_id: ThreadId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 256))]
                run_id: Option<RunId>,
                /// Route to the thread owner when remoteMergeAndReceipts is advertised.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Create a thread, optionally with its first input.
            StartThread {
                /// Additional local folders for the same agent session; cwd stays primary.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                additional_workspace_roots: Option<Vec<String>>,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(deserialize_with = "known_thread_kind")]
                #[ts(as = "ThreadKindKnown")]
                #[schemars(with = "ThreadKindKnown")]
                kind: ThreadKind,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                title: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                bot_id: Option<BotId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                parent: Option<ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                side_chat_of: Option<ThreadId>,
                /// Destination machine; omitted for the local host. If offline, the UI keeps the send
                /// queued. It never automatically resends; `clientRequestId` makes execution at most once.
                /// With `sideChatOf`, the parent's machine: the side chat starts there (host status
                /// `remoteSideChatFork`).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// Required for ordinary threads. A side chat can inherit its parent's selection.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                model_selection: Option<ModelSelection>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "known_runtime_mode"
                )]
                #[ts(optional, as = "Option<RuntimeModeKnown>")]
                #[schemars(with = "Option<RuntimeModeKnown>")]
                runtime_mode: Option<RuntimeMode>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "known_interaction_mode"
                )]
                #[ts(optional, as = "Option<ProviderInteractionModeKnown>")]
                #[schemars(with = "ProviderInteractionModeKnown")]
                interaction_mode: Option<ProviderInteractionMode>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                cwd: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                text: Option<String>,
                /// Attachments for the first message, with `text` (C5-36): the same shape and rules as
                /// `send_input`'s `attachments`, including draft uploads minted without a thread, which
                /// this start binds to the new thread. `null` reads as absent, as for `send_input`.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "known_attachments"
                )]
                #[ts(optional, as = "Option<Vec<ChatAttachmentInput>>")]
                #[schemars(with = "Option<Vec<ChatAttachmentInput>>")]
                attachments: Option<Vec<ChatAttachment>>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                mode: Option<StartMode>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "workspace_strategy_input"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::WorkspaceStrategy")]
                workspace_strategy: Option<crate::WorkspaceStrategy>,
                /// The project the thread belongs to (C5-22, P5-W; v1 `thread.create` `projectId`).
                /// Absent-only (null is invalid), same id rule as the MCP inputs' `projectId`. The host
                /// refuses an unknown project with `not_found` / `project_not_found` (the reason the
                /// project frames use) and an archived one with `failed_precondition` /
                /// `project_archived` (a GOAT 2 reason, new with this field); when `cwd` is absent the
                /// thread starts in the project's `workspaceRoot`. The thread records it as
                /// `thread.created` `projectId`. A host
                /// build without that wiring answers a frame carrying it with `unavailable` /
                /// `not_available` (passing: a resend with the same `clientRequestId` runs again),
                /// never by starting a thread without its project.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "start_project_id"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::ProjectText")]
                project_id: Option<crate::ProjectId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                context_records: Option<Vec<crate::ComposerContextRecord>>,
            },
            /// The bot-to-bot exchanges that started in a conversation ([crate::BOT_EXCHANGES_CAPABILITY]).
            #[serde(rename = "bot_exchange_list")]
            BotExchangeList {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// The conversation where the exchange started.
                thread_id: ThreadId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// The requests of one exchange, at most [crate::BOT_EXCHANGE_PAGE_MAX] from the one after `after`.
            #[serde(rename = "bot_exchange_read")]
            BotExchangeRead {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// The conversation where the exchange started.
                thread_id: ThreadId,
                #[schemars(length(min = 1, max = 256))]
                exchange_id: String,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "String")]
                after: Option<String>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Stop or continue a whole exchange, or send one of its requests once more. `continue` needs the `revision` on
            /// screen and is refused when it is an old one. `resend` needs the `legId`.
            #[serde(rename = "bot_exchange_action")]
            BotExchangeAction {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// The conversation where the exchange started.
                thread_id: ThreadId,
                #[schemars(length(min = 1, max = 256))]
                exchange_id: String,
                action: crate::BotExchangeActionKnown,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    with = "crate::serde_util::safe_u64_nonnull"
                )]
                #[ts(optional, as = "Option<u64>")]
                #[schemars(with = "u64")]
                revision: Option<u64>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "String")]
                leg_id: Option<String>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Stop the thread's current run (the explicit Stop button). With `expectedRunId` never another
            /// run than that one: while another one is active the Stop changes nothing and answers
            /// `conflict` / `stale_run`. An older host ignores the field.
            StopThread {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "RunId")]
                expected_run_id: Option<RunId>,
            },
            /// Stop a specific unowned native Codex turn that holds this thread's next start (GOAT 1
            /// `orchestration.stopHeldTurn`, `CodexHeldTurnStop.ts`). Names the exact `nativeTurnId`
            /// shown in `ThreadCard.startHold`, so an owned turn or replacement turn is never stopped;
            /// the pending start waits for that foreign turn to end and then starts automatically.
            #[serde(deserialize_with = "closed_stop_held_turn")]
            #[schemars(extend("additionalProperties" = false))]
            StopHeldTurn {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                native_turn_id: String,
                /// The thread's machine when it runs on another one: this host forwards the command there
                /// (host status `remoteMoreThreadCommands`; a host before it refuses the field).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Pause the named live run or continue the named confirmed pause once.
            #[serde(deserialize_with = "closed_persistence_control")]
            #[schemars(extend("additionalProperties" = false))]
            PersistenceControl {
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(with = "String", length(min = 1, max = 256))]
                thread_id: ThreadId,
                action: crate::PersistenceControlAction,
                #[schemars(with = "String", length(min = 1, max = 256))]
                expected_run_id: RunId,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Direct non-chat 1-click control of a thread's native provider goal
            /// (`thread/goal/set { origin: "user", status: "active" | "paused" }` and
            /// `thread/goal/clear { origin: "user" }`). Never injects a user chat message, never sends
            /// an empty `turn/start`, and never writes a synthetic assistant turn.
            #[serde(deserialize_with = "closed_goal_control")]
            #[schemars(extend("additionalProperties" = false))]
            GoalControl {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                action: crate::GoalControlAction,
                /// The thread's machine when it runs on another one: this host forwards the command there
                /// (host status `remoteMoreThreadCommands`; a host before it refuses the field).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Stop chosen agents of `threadId` (the parent): app-owned child threads and provider-native
            /// subagents, each fenced by the run the client saw (P3-A agents view). Closed like the other
            /// closed frames, with 1..=256 `targets`, each agent named once (a repeat refuses the frame).
            /// Answer: `command_result` with `value.stopAgents`, one [crate::StopAgentResult] per target
            /// in request order; a `threadId` that does not exist answers `thread_not_found` and stops
            /// nothing. The real host refuses with
            /// `not_available` (through normal deduplication) until lane E2 builds it; the host it builds
            /// must follow these rules:
            ///
            /// - Fence: stop only the run `expectedRunId` names: for a thread target, that child's active
            ///   run; for a native target, the subagent while the parent's active run is `expectedRunId`.
            ///   Any other active run, or none, answers `not_running` and stops nothing, so a run started
            ///   after the client's snapshot is never stopped.
            /// - A thread target interrupts that one run and then always holds that child's queue, the
            ///   same hold `stop_thread` sets and released the same way: queued follow-ups stay queued
            ///   (not cancelled) until `resume_queue` or the next send that releases a `stop_thread` hold
            ///   (a person's input to the child, or the parent's `thread.send` to it). A stop never
            ///   releases it. Cascades to active descendants: when `expectedRunId` matches the child's
            ///   active run, wait-mode children and active app-owned descendant threads under that child
            ///   also receive a stop (`hold: true`), while the response still reports only the requested
            ///   target thread; when `expectedRunId` does not match (`not_running`), neither the child nor
            ///   any descendant is touched. A thread target that is not a child of `threadId` answers
            ///   `failed` and stops nothing.
            /// - `stopped` only after the terminal outcome: for a thread target that run's `run.finished`,
            ///   for a native target the subagent item's terminal status. The host waits at most 10 s per
            ///   command, for all targets in parallel; a target not terminal by then answers `stopping`,
            ///   and the client follows the card / item stream (it never infers the outcome from coalesced
            ///   cards). `runId` names the run stopped or stopping.
            /// - `unsupported`: the driver has no single-subagent stop. The planned engine capability is
            ///   `EngineSession::stop_subagent(subagent_id) -> Stopped | NotRunning | Unsupported`
            ///   (default `Unsupported`) in lane E's engine-api crate; it does not exist yet.
            /// - `failed`: the stop could not be delivered (engine error) or the target is not this
            ///   thread's agent.
            /// - Idempotency: `clientRequestId` reserves its arguments (other arguments with the same key
            ///   answer `idempotency_conflict`), but the result is not replayed: a retry with the same key
            ///   and arguments runs again and reports the current state, and the run fence means it never
            ///   stops a later run.
            #[serde(deserialize_with = "closed_stop_agents")]
            #[schemars(extend("additionalProperties" = false))]
            StopAgents {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                /// The thread's machine when it runs on another one: this host forwards the command there
                /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                #[schemars(length(min = 1, max = 256))]
                targets: Vec<crate::StopAgentTarget>,
            },
            /// Release a queue held after a stop.
            ResumeQueue {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                /// The thread's machine when it runs on another one: this host forwards the command there
                /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// Optional optimistic CAS revision (`queueRevision`).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    with = "crate::serde_util::safe_u64_nonnull"
                )]
                #[ts(optional, type = "number")]
                #[schemars(with = "u64")]
                expected_queue_revision: Option<u64>,
            },
        }
    };
}
