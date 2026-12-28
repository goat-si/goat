//! `ClientFrame` variants, part 3 of 10: MCP servers, skills, secrets, bots, turn items, assets and providers. Each part appends its variants and passes
//! them on; the last part calls `client_frame_enum!` in `subscribe.rs`, which declares the enum.

macro_rules! client_frame_providers_bots {
    ($($variants:tt)*) => {
        client_frame_threads_git! {
            $($variants)*
            /// URL and secret values can hold credentials, which never cross Pen 2 (another machine's
            /// servers change through `patch_mcp_server`).
            UpsertMcpServer {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                name: String,
                server: crate::skills_mcp::McpServerInput,
                /// Add or change this MCP server on another Pen-linked machine (only sent when
                /// `host_status.remoteMcpEdit` is true): that machine stores it; the secret values travel
                /// once, are written only into that machine's secret store and are never echoed back.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Turn an existing external MCP server on or off and drop stored keys (`env` names or header
            /// names), keeping everything else as stored. Carries no command, argument, URL or secret text,
            /// so it is the one MCP server edit that may target another machine (`machine`, host status
            /// `remoteSkillsMcp`). Answered with an empty value; the settings feed shows the result.
            PatchMcpServer {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                name: String,
                /// New `enabled` value. Absent leaves it as it is; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                enabled: Option<bool>,
                /// Stored keys to delete with their secrets. A name the server does not have is ignored.
                #[serde(default, skip_serializing_if = "Vec::is_empty")]
                #[ts(as = "Option<Vec<String>>", optional)]
                #[schemars(length(max = 64))]
                remove_keys: Vec<String>,
                /// Target another Pen-linked machine (only sent when `host_status.remoteSkillsMcp` is true).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Remove an external MCP server and delete all of its stored secrets from `FileSecretStore`.
            RemoveMcpServer {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                name: String,
                /// Target another Pen-linked machine (only sent when `host_status.remoteSkillsMcp` is true).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Rescan skills across workspace (when `threadId` or `cwd` is provided), `<dataDir>/skills`,
            /// and user-global skill roots (`~/.gemini/config/skills`, `~/.codex/skills`, `~/.claude/skills`,
            /// `~/.agents/skills`), deduplicated in exact send-path precedence order.
            RescanGlobalSkills {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Optional active thread whose workspace (`cwd`) skill roots are included ahead of global
                /// skill roots. Absent-only.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                /// The thread's machine when it runs on another one: this host asks that machine for the
                /// thread's skills (its global and workspace skill roots; `cwd` is not sent) (host status
                /// `remoteSkills`). A host before it refuses the field. Without `threadId`: that machine's
                /// own global skill inventory (Settings > Skills & MCP, host status `remoteSkillsMcp`).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// Optional absolute workspace directory whose local skill roots are included ahead of
                /// global skill roots when `threadId` is omitted or has no cwd. Absent-only.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 4096))]
                cwd: Option<String>,
                /// When `true`, also append named built-in skills (`goat-discipline`, `goat-docs`) at
                /// lowest precedence after disk roots. Absent-only.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                include_built_in: Option<bool>,
            },
            /// Remove a global skill (`goat:<folder>`) from `<dataDir>/skills` without following symlinks
            /// and return the updated inventory.
            RemoveGlobalSkill {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                name: String,
                /// Target another Pen-linked machine (only sent when `host_status.remoteSkillsMcp` is true).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// The person's answer to a `secret` request (docs/structure/71 I-3). The value is never logged,
            /// stored in goat.jsonl, kept in the dedupe cache or echoed; the host hands it to the asking
            /// thread without writing it to the log. Answered by `command_result`: ok, or an error whose
            /// `reason` is a [crate::secret::SecretRequestFailureReason] value when the answer itself failed
            /// (v1 `secretRequest.ts:53-84`), or one of the generic command reasons every command can return
            /// (`not_available`, `invalid_request`, `thread_not_found`, `request_not_found`). Until lanes E
            /// and P2-E deliver answers, the host refuses every answer with `not_available`.
            AnswerSecretRequest {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                /// The thread's machine when it runs on another one: this host sends the answer to that
                /// machine only, over the direct peer link, before any cache (host status
                /// `remoteSecretAnswers`). A host before it refuses the field.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                request_id: crate::ids::RequestId,
                answer: crate::secret::SecretRequestAnswer,
            },
            /// List metadata-only descriptors for host-managed secrets. Never returns raw secret values.
            ListSecrets {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Settings > Security & System for another Pen-linked machine (only sent when
                /// `host_status.remoteSecrets`): that machine's secret vault answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Create a host-managed secret in the owner-only local vault and return its metadata entry.
            /// Raw secret bytes are never logged, cached in the dedupe store, or echoed in any reply or error.
            CreateSecret {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                name: String,
                scope: crate::secret::SecretScope,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                domain: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                description: Option<String>,
                value: crate::secret::SecretPlaintext,
                /// Settings > Security & System for another Pen-linked machine (only sent when
                /// `host_status.remoteSecrets`): that machine's secret vault answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Rotate the stored value of an existing host-managed secret and return its updated metadata.
            /// Raw secret bytes are never logged, cached in the dedupe store, or echoed in any reply or error.
            RotateSecret {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                id: String,
                value: crate::secret::SecretPlaintext,
                /// Settings > Security & System for another Pen-linked machine (only sent when
                /// `host_status.remoteSecrets`): that machine's secret vault answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Revoke and delete a host-managed secret by id.
            RevokeSecret {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                id: String,
                /// Settings > Security & System for another Pen-linked machine (only sent when
                /// `host_status.remoteSecrets`): that machine's secret vault answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Slack channel settings (Settings > Channels > Slack); served when `host_status.slackChannel`.
            /// A `configure` op carries write-only tokens: never log or persist this frame.
            SlackChannel {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                request: crate::slack::SlackChannelOp,
                /// Settings > Bots & Channels for another Pen-linked machine (only sent when
                /// `host_status.remoteBots`): that machine's bots and channels answer.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Unified multi-platform bot channel settings & onboarding (Slack, Discord, Telegram);
            /// served when `host_status.botChannels` is true.
            /// Ops such as `configure_byob` and `complete_oauth` carry write-only credentials or
            /// handoff codes: never log or persist this frame.
            BotChannel {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                request: crate::bot_channels::BotChannelOp,
                /// Settings > Bots & Channels for another Pen-linked machine (only sent when
                /// `host_status.remoteBots` and `host_status.botChannels` are true).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// B-08 external bot HTTP API settings (`gbak_` keys, owner grant, call audit).
            BotApi {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// B-08 Settings > Bots > API: this computer's bots only. `enable` and
                /// `rotate_key` answer the new key once: never log, cache or persist the answer.
                request: crate::bot_api::BotApiOp,
            },
            /// Proactive Bot Activity Memory, Morning Briefing, Contextual Nudge, and human-confirmed
            /// channel Draft Reply operations. Authenticated owner UI / paired-phone sessions only.
            ProactiveAction {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                action: Box<crate::ProactiveAction>,
            },
            UpdateBot {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                bot_id: BotId,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                name: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                purpose: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                face: Option<BotFace>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                default_model_selection: Option<ModelSelection>,
                /// v1 `BotInstructions`: at most 16384 characters (as `BotProfile.instructions`).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    with = "crate::serde_util::instructions"
                )]
                #[ts(optional, as = "Option<String>")]
                #[schemars(with = "Option<String>", length(max = 16384))]
                instructions: Option<String>,
                /// Bidirectional shared-memory isolation (`BotProfile.exclude_shared_memory`): when true the
                /// bot reads and writes only `bots/<botId>/` memory.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                exclude_shared_memory: Option<bool>,
                /// Replaces this bot's session capability selection when present.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                capabilities: Option<crate::bot::BotSessionCapabilities>,
                /// `BotProfile.tools` (v1 `ChannelUpdateBotInput.tools`): absent leaves them unchanged.
                /// Narrowing them ends the bot's running work (`run.finished` `stoppedBy:
                /// "tools_changed"`) and replaces its session.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                tools: Option<crate::bot::BotTools>,
                /// Replaces `BotProfile.connectors` when present; absent leaves it unchanged.
                /// Narrowing ends active runs (`stoppedBy: "tools_changed"`) and bumps policy_version.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                connectors: Option<crate::connector::BotConnectorBindings>,
                /// Replaces `BotProfile.approvedFallbacks` (an empty list clears it); absent keeps it.
                /// Checked against the bot's model after this change ([crate::validate_approved_fallbacks]):
                /// `invalid_request` names the entry that fails.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                approved_fallbacks: Option<Vec<crate::ApprovedFallback>>,
                /// The bot thread's runtime mode (`BotProfile.runtimeMode`): absent leaves it
                /// unchanged. Applied to the bot's own thread like a runtime mode picked in its chat.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                runtime_mode: Option<crate::RuntimeMode>,
                /// Sets `BotProfile.finalConfirm` (absent leaves it unchanged).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                final_confirm: Option<bool>,
                /// Sets `BotProfile.defaultWorkMachineId` (#6216): a machine node id sets it, null clears
                /// it, absent leaves it. An invalid id refuses the update. A host that does not advertise
                /// `host_status.executionMachineDefaults` ignores it, so a client checks the answer.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    serialize_with = "crate::execution_machine::work_machine::serialize_patch",
                    deserialize_with = "crate::execution_machine::work_machine::deserialize_patch"
                )]
                #[ts(optional, as = "Option<Option<String>>")]
                #[schemars(with = "Option<String>")]
                default_work_machine_id: Option<Option<String>>,
                /// Settings > Bots & Channels for another Pen-linked machine (only sent when
                /// `host_status.remoteBots`): that machine's bots and channels answer.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// The Pool owner a paired phone saw when it changed a Hub bot's model through a
                /// secondary (`machine` names the Hub). That secondary refuses the change unless its
                /// applied owner still matches; it never forwards this field, and the Hub checks its own.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional, as = "Option<crate::ExpectedPoolOwner>")]
                #[schemars(with = "crate::ExpectedPoolOwner")]
                expected_pool_owner: Option<Box<crate::ExpectedPoolOwner>>,
                /// Replaces `BotProfile.fastRouting` (B-13) when present; absent leaves it. Sent only to
                /// a host whose `host_status.botTurnEconomy` is true; checked with
                /// [crate::BotFastRoutingConfig::validate].
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                fast_routing: Option<crate::BotFastRoutingConfig>,
                /// Replaces `BotProfile.cachePolicy` (B-13) when present; absent leaves it. Sent only to
                /// a host whose `host_status.botTurnEconomy` is true; checked with
                /// [crate::BotCachePolicyConfig::validate].
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                cache_policy: Option<crate::BotCachePolicyConfig>,
            },
            /// Archive a member bot: stops active runs, pauses bound scheduled tasks, and keeps its
            /// session thread read-only. The main bot cannot be archived. Reversible via `restore_bot`.
            #[serde(deserialize_with = "closed_archive_bot")]
            #[schemars(extend("additionalProperties" = false))]
            ArchiveBot {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                bot_id: BotId,
                /// Settings > Bots & Channels for another Pen-linked machine (only sent when
                /// `host_status.remoteBots`): that machine's bots and channels answer.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Restore an archived member bot and resume scheduled tasks paused when it was archived.
            #[serde(deserialize_with = "closed_restore_bot")]
            #[schemars(extend("additionalProperties" = false))]
            RestoreBot {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                bot_id: BotId,
                /// Settings > Bots & Channels for another Pen-linked machine (only sent when
                /// `host_status.remoteBots`): that machine's bots and channels answer.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Open, close or reopen one of a bot's chat tabs (#4246, [crate::BotProfile::chat_tabs];
            /// host status `botChatTabs`). Answered with `botId`, `threadId` (the tab's thread) and
            /// the updated `bot`, which the cards feed also sends as `bot_changed`. Refused for an
            /// archived bot, for the session thread on close, and past [crate::BOT_CHAT_TABS_MAX].
            #[serde(deserialize_with = "closed_bot_chat_tab")]
            #[schemars(extend("additionalProperties" = false))]
            BotChatTab {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                bot_id: BotId,
                action: crate::BotChatTabAction,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// Required when targeting a remote Hub. Both machines check the applied owner.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional, as = "Option<crate::ExpectedPoolOwner>")]
                #[schemars(with = "crate::ExpectedPoolOwner")]
                expected_pool_owner: Option<Box<crate::ExpectedPoolOwner>>,
            },
            /// Atomically wipe a single bot's durable memory (`bots/<botId>/MEMORY.md` and
            /// bot-scoped episodic/routine memory files + FTS/vector index entries) and invalidate
            /// live injected memory on active sessions for that bot. Leaves bot configuration,
            /// global rules, other bots' memory, and chat transcripts intact.
            #[serde(deserialize_with = "closed_reset_bot_memory")]
            #[schemars(extend("additionalProperties" = false))]
            ResetBotMemory {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                bot_id: BotId,
                /// Settings > Bots & Channels for another Pen-linked machine.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// Required for a remote reset. Both ends verify the confirmed Hub and roster.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional, as = "Option<crate::ExpectedPoolOwner>")]
                #[schemars(with = "crate::ExpectedPoolOwner")]
                expected_pool_owner: Option<Box<crate::ExpectedPoolOwner>>,
            },
            /// Permanently delete an archived member bot, its notes, its bound scheduled tasks, and its
            /// session thread. Requires the bot to be archived first; the main bot cannot be deleted.
            #[serde(deserialize_with = "closed_delete_bot")]
            #[schemars(extend("additionalProperties" = false))]
            DeleteBot {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                bot_id: BotId,
                /// Settings > Bots & Channels for another Pen-linked machine (only sent when
                /// `host_status.remoteBots`): that machine's bots and channels answer.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Settings > Bots & Channels on another Pen-linked machine (only sent with `machine`, when
            /// `host_status.remoteBots`): that machine's bots, archived ones included. Answer:
            /// `command_result` with `bots`. A read. Closed; never echoes input.
            #[serde(deserialize_with = "closed_list_bots")]
            #[schemars(extend("additionalProperties" = false))]
            ListBots {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Settings > Bots & Channels for another Pen-linked machine (only sent when
                /// `host_status.remoteBots`): that machine's bots and channels answer.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// The Pool's primary computer (W2-Pool, only sent while `host_status.poolBrain`): `primary` names the
            /// desktop that should answer for the Pool's main bot whenever it is awake; absent sets Auto (the main
            /// bot's machine). Owner session. Answer: `command_result` with `poolPrimary`; a worker machine is
            /// refused. Closed; never echoes input.
            #[serde(deserialize_with = "closed_pool_primary_set")]
            #[schemars(extend("additionalProperties" = false))]
            PoolPrimarySet {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(
                    with = "String",
                    length(min = 1, max = 256),
                    regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
                )]
                primary: Option<String>,
            },
            ListBotProposals {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
            },
            ResolveBotProposal {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                proposal_id: String,
                accept: bool,
            },
            ListBotNotes {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                bot_id: BotId,
            },
            /// The bot's work rows from the host's work ledger (`CommandValue.botWork`); live changes
            /// come as `bot_work_changed` on the cards subscription. Empty while the ledger does not run
            /// (`host_status.botWorkLedger` false).
            ListBotWork {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                bot_id: BotId,
            },
            /// Wait on a stalled worker (the person's Wait next to Stop on the watchdog's notice): its
            /// work row leaves "no progress" and that quiet stretch is not reported again. Answers
            /// `not_found` when the host tracks no such worker run.
            WorkStallWait {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                run_id: RunId,
                /// The notice's `stall.lastActivityAt`: a Wait from an older quiet stretch of the same run
                /// answers `not_found` instead of quieting a newer stall.
                last_activity_at: String,
            },
            /// Stop only the worker run and quiet stretch named by a watchdog notice.
            WorkStallStop {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                run_id: RunId,
                last_activity_at: String,
            },
            WriteBotNotes {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                bot_id: BotId,
                text: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                expected_revision: Option<String>,
            },
            /// Records the person's read position: the host keeps `lastReadSeq` per thread in
            /// `~/.goat2/ui-state.json` (batched writes), never in the thread log. Cards then derive
            /// `unread` from it.
            MarkRead {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                /// Machine that owns the thread; omitted for this host. A remote thread's read state lives on its
                /// own machine, so the person's desktop, phone and reloads all see the same read state.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64")]
                seq: u64,
                /// Whether a person was there (host_status readAttended); absent means true. false only moves the read
                /// mark: the person's phone keeps its alert until an attended read, which may name the same seq.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                attended: Option<bool>,
            },
            /// Marks one group's threads read up to a rollup sequence (capability
            /// [crate::ZERO_IDLE_BOOTSTRAP_CAPABILITY]). Only direct members on that machine whose newest news is at
            /// or below `untilSeq` change; a thread with later news stays unread. Another epoch, an unknown group or an
            /// `untilSeq` above the current sequence is refused and changes nothing. Never repeat a refused frame
            /// with a newer row's sequence unless the person asks again: that row can cover news nobody saw.
            MarkGroupRead {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// `groupKey` of the row.
                group_key: String,
                /// `latestSeq` of the row the person saw.
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64")]
                until_seq: u64,
                /// `epoch` of the frame that carried the row.
                epoch: Epoch,
                /// Machine of the row; omitted for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// mark_read for many threads of one machine at once (host_status markReadMany). The threads are
            /// marked in one step and their cards go out together. A thread that is gone fails alone, in
            /// value.markReadMany.failed. A repeated thread keeps its highest seq.
            MarkReadMany {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Machine that owns the threads; omitted for this host. This host answers remote_outdated,
                /// with nothing sent, when that machine does not take the batch: send single mark_read then.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                #[serde(deserialize_with = "crate::read_marks::bounded_read_marks")]
                #[schemars(length(min = 1, max = 500))]
                entries: Vec<crate::ReadMark>,
                /// Whether a person was there (host_status readAttended); absent means true. false only moves the read
                /// mark: the person's phone keeps its alert until an attended read, which may name the same seq.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                attended: Option<bool>,
            },
            /// Rereads detail every time, never cached; a readable subagent transcript may add reply-only subagentActivity.
            GetTurnItem {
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
                item_id: ItemId,
                /// The run whose `item.completed` to return (C5-27). Item ids can repeat across runs in
                /// older logs (ACP before P2-B's fix); pass `runId` to address one turn's item. Absent:
                /// the newest `item.completed` with that `itemId`, as before. Absent-only (null invalid),
                /// 1..=256 UTF-16 units like the other client frame ids (serde; the schema's `maxLength`
                /// counts code points, so it admits up to 256 supplementary characters that serde refuses).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "optional_client_run_id"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 256))]
                run_id: Option<RunId>,
            },
            /// Mint a URL for one of the thread's attachments (html-render and McpApp frames load it).
            /// Answer: `command_result` with `assetUrl`; code `not_found` with reason `thread_not_found` for a
            /// missing thread or `attachment_not_found` for a missing or gone attachment.
            #[serde(deserialize_with = "closed_create_asset_url")]
            #[schemars(extend("additionalProperties" = false))]
            CreateAssetUrl {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                /// The thread's machine when it runs on another one: this host asks that machine for the URL
                /// and serves its bytes itself (host status `remoteAssets`). A host before it refuses the field.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                attachment_id: String,
            },
            #[serde(deserialize_with = "closed_artifact_list")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactList {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                project_id: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                thread_id: Option<ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                kind: Option<crate::ArtifactKind>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                limit: Option<u32>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                cursor: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref") ]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            #[serde(deserialize_with = "closed_artifact_get")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactGet {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref") ]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            #[serde(deserialize_with = "closed_artifact_read_text")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactReadText {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                version: Option<u32>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref") ]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            #[serde(deserialize_with = "closed_artifact_create")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactCreate {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                title: String,
                kind: crate::ArtifactKind,
                text: String,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                project_id: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                thread_id: Option<ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref") ]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            #[serde(deserialize_with = "closed_artifact_promote")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactPromote {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                path: String,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                title: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                kind: Option<crate::ArtifactKind>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref") ]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Change the retention pin for one immutable version.
            #[serde(deserialize_with = "closed_artifact_set_pinned")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactSetPinned {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                version: u32,
                pinned: bool,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            #[serde(deserialize_with = "closed_artifact_restore")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactRestore {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                version: u32,
                expected_version: u32,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref") ]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Delete an artifact for good, every version with it (pinned ones too). `expectedVersion`
            /// must be the latest version; a version held by a share or offline snapshot keeps the
            /// artifact (`invalid_request`). Files saved to a workspace stay. Answer: `command_result`
            /// with `artifactDeleted`; subscribers get `artifact_updated` with `deleted`.
            #[serde(deserialize_with = "closed_artifact_delete")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactDelete {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                expected_version: u32,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Rename an artifact (trimmed, 1-200 characters, no control characters). No new version.
            /// Answer: `command_result` with `artifactDetail`.
            #[serde(deserialize_with = "closed_artifact_rename")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactRename {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                title: String,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Save a person's edit of the text as a new version made from `expectedVersion` (the
            /// latest, else `version_conflict`). Answer: `command_result` with `artifactWrite`.
            #[serde(deserialize_with = "closed_artifact_update")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactUpdate {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                expected_version: u32,
                text: String,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Star or unstar the whole artifact (a bookmark, apart from version pins). Answer:
            /// `command_result` with `artifactDetail`.
            #[serde(deserialize_with = "closed_artifact_set_starred")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactSetStarred {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                starred: bool,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Write one version's text (none = the latest) to `path`, relative to the workspace of
            /// `threadId`: the reverse of `artifact_promote`. A path that leaves the workspace,
            /// passes through a link or names `.git` is refused; an existing file is replaced only
            /// with `overwrite` (else `conflict` / `file_exists`). Local UI only. Answer:
            /// `command_result` with `artifactSaved`.
            #[serde(deserialize_with = "closed_artifact_save_to_workspace")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactSaveToWorkspace {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                version: Option<u32>,
                thread_id: ThreadId,
                path: String,
                #[serde(default, skip_serializing_if = "crate::serde_util::is_false")]
                #[ts(as = "Option<bool>", optional)]
                overwrite: bool,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Render one version of a durable artifact in a frame (GOAT Artifacts P1-C, capability
            /// [crate::ARTIFACTS_CAPABILITY]): the host mints `/api/artifacts/render/{token}/index.html`,
            /// served with `frame-ancestors` set to `shell`'s exact origin, and, when `capabilities` asks
            /// for a bridge the artifact declared, a bridge handle for `/api/artifacts/storage/{op}` bound to
            /// this connection, the artifact, the version, the granted bridges and a new frame generation.
            /// Answer: `command_result` with `artifactRender`; `not_available` with the store off. With
            /// `machine` the artifact lives on that machine and is read over Pen 2 and verified against its
            /// SHA-256 before anything is served. Local UI connections only. Never replayed: every open is a
            /// new frame generation.
            #[serde(deserialize_with = "closed_artifact_render_open")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactRenderOpen {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                /// The version to render; none = the latest.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                version: Option<u32>,
                shell: crate::ArtifactRenderShell,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                capabilities: Option<crate::ArtifactRenderCapabilities>,
                /// The machine that owns the artifact when it is another one.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Ask for a URL to upload one attachment's bytes to (C5-36; v1 `attachment.createUploadUrl`,
            /// assets.ts:110-148 @916b5ccc1b2). Answer: `command_result` with `attachmentUpload`
            /// ({attachmentId, relativeUrl, expiresAt}); `not_found` / `thread_not_found` for a missing
            /// thread (when one is named); `not_available` (passing) on a host that does not serve uploads
            /// yet. The same
            /// `clientRequestId` replays the same answer, also after the URL expired (its PUT then fails);
            /// a client that needs a fresh URL sends a new `clientRequestId` and gets a new attachment id.
            /// The upload itself is host HTTP, not a frame: `POST <relativeUrl>` (v1's method,
            /// attachmentUploadQueue.ts:166, `Content-Type` the attachment's MIME type; the host also takes
            /// `PUT` the same way) on the host's HTTP origin (same CORS as `/api/assets`), the body exactly
            /// `sizeBytes` raw bytes, before `expiresAt`.
            /// Answers: 200 with the [crate::ChatAttachment] to name in `send_input` (its `blob` set by the
            /// host); 400 when the body is not exactly `sizeBytes`; 401 or 404 for a bad or expired token;
            /// 409 when other bytes were already uploaded under it (the same bytes again answer the same);
            /// 413 when a declared `Content-Length` passes `sizeBytes` (answered before reading the body; v1
            /// answered 400), and when a streamed body passes it (the host stops reading there); 503 with `Retry-After: 1` while the host is busy with 4 uploads (the
            /// client retries) (v1 AttachmentUpload.ts:141-248). The bytes land in the thread's
            /// blobs (for a draft upload, once an input binds it to a thread); an upload no input names is
            /// removed after
            /// [crate::limits::PENDING_ATTACHMENT_MAX_AGE_MS]. Local UI only until the phone router serves
            /// the PUT route (R-D). Closed; bad input gets one fixed error that never echoes it.
            #[serde(deserialize_with = "closed_create_attachment_upload_url")]
            #[schemars(extend("additionalProperties" = false))]
            CreateAttachmentUploadUrl {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// The thread the bytes are for. Absent for a new-thread draft (v1 minted per environment,
                /// attachmentUploadQueue.ts:287): the upload is then bound to the thread of the first
                /// `send_input` or `start_thread` that names its id, atomically with accepting that input; any other thread
                /// naming it later, or an upload minted for a different thread, gets `not_found` /
                /// `attachment_not_uploaded`; the host reveals nothing about other threads. An unbound upload's token covers only the
                /// attachment's own id, type, name, MIME type and size. Absent-only; null is invalid.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                attachment: crate::AttachmentUploadRequest,
            },
            /// Removes an unused pending draft upload (`attachments.delete`, #6592). Only unowned,
            /// unsent, unbound draft uploads can be removed; already-deleted uploads succeed
            /// idempotently and missing/bound/foreign ids return `not_found`.
            #[serde(deserialize_with = "closed_delete_attachment_upload")]
            #[schemars(extend("additionalProperties" = false))]
            DeleteAttachmentUpload {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                attachment_id: String,
            },
            /// One request from the McpApp of a finished tool call (`itemId`). Answer: `command_result`
            /// with `mcpCallTool`, `mcpToolInfo` or `mcpReadResource` (ok for `update_model_context`); a
            /// refusal's `error.reason` is a [crate::McpAppRequestErrorReason] value.
            /// With `machine` the request goes to the thread's own machine over Pen 2
            /// (`ui_thread_control.mcp_apps/1`); an older machine is refused with `remote_outdated`.
            #[serde(deserialize_with = "closed_mcp_app_request")]
            #[schemars(extend("additionalProperties" = false))]
            McpAppRequest {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                item_id: ItemId,
                request: crate::mcp_app::McpAppRequestBody,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            #[serde(deserialize_with = "closed_refresh_providers")]
            #[schemars(extend("additionalProperties" = false))]
            RefreshProviders {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                instance_id: Option<ProviderInstanceId>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "provider_cwd"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 4096), regex(pattern = r"\S"))]
                cwd: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                refresh_models: Option<bool>,
                /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            ProviderInstallStart {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            ProviderInstallCancel {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                operation_id: String,
                /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// v1 `provider.install.remove`: remove the driver's CLI this host can remove (an npm global
            /// install of its recipe package, `install.canRemove`). Answered with `installState`.
            ProviderInstallRemove {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// v1 `server.updateProvider`: update the instance's installed CLI to the latest release with
            /// its vendor's installer. Answered with `installState`; progress on the providers feed.
            UpdateProvider {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            ProviderAuthStart {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                method_id: Option<String>,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Contains secrets: never log or persist this frame, including goat.jsonl and tracing.
            ProviderAuthRespond {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                #[serde(with = "crate::serde_util::auth_operation_id")]
                #[ts(as = "String")]
                #[schemars(with = "String", length(min = 1, max = 128), regex(pattern = r"\S"))]
                flow_id: String,
                #[serde(with = "crate::serde_util::auth_operation_id")]
                #[ts(as = "String")]
                #[schemars(with = "String", length(min = 1, max = 128), regex(pattern = r"\S"))]
                interaction_id: String,
                response: ProviderAuthResponse,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// v1 `provider.auth.complete`: finish a browser sign-in whose interaction `acceptsCallback`
            /// with the address the browser was sent back to. Contains secrets (the sign-in code): never
            /// log or persist this frame, including goat.jsonl and tracing. Answered with `authState`.
            ProviderAuthComplete {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                #[serde(with = "crate::serde_util::auth_operation_id")]
                #[ts(as = "String")]
                #[schemars(with = "String", length(min = 1, max = 128), regex(pattern = r"\S"))]
                flow_id: String,
                #[ts(as = "String")]
                #[schemars(with = "String", length(min = 1, max = 16384), regex(pattern = r"\S"))]
                callback_url: crate::SignInCallbackUrl,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            ProviderAuthCancel {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                flow_id: String,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            ProviderAuthLogout {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            AcceptAcpRegistryUrlAuth {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                elicitation_id: String,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            SearchAcpRegistry {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                query: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                limit: Option<u32>,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            PrepareAcpRegistryAgent {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                agent_id: String,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// v1 `server.uninstallAcpRegistryManagedBinary`: remove a registry agent's downloaded binary
            /// unless an instance still uses it or it was prepared in the last 30 seconds. Answered with
            /// `registryUninstall`.
            UninstallAcpRegistryManagedBinary {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                agent_id: String,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// v1 `server.listAcpRegistrySessions`: one page (at most 256) of the sessions the agent of
            /// `acpRegistry` instance `instanceId` keeps for project `projectId`'s folder. Answered by
            /// command_result with `acpSessions`; ask again with its `nextCursor` for the next page. An
            /// agent that does not advertise `sessionCapabilities.list` is never asked: `not_available`.
            ListAcpRegistrySessions {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                project_id: crate::ProjectId,
                /// A `nextCursor` an earlier page of the same instance and project returned (v1's 2,048 bound).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(length(max = 2048))]
                cursor: Option<String>,
                /// List on another Pen-linked machine (only sent when `host_status.remoteProviderFlows` is
                /// true): that machine resolves its own project and asks its own agent.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            SetProviderInstance {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                driver: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                acp_agent_id: Option<String>,
                enabled: bool,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                display_name: Option<String>,
                /// v1 `ProviderUpdateInput.config`: driver settings merged key by key, `null` removes one.
                #[serde(default, skip_serializing_if = "ProviderConfigPatch::is_empty")]
                #[ts(optional, as = "Option<ProviderConfigPatch>")]
                config: ProviderConfigPatch,
                /// v1 `EnvironmentPatch`: variables set or removed by name. Values are secrets: never
                /// log or persist this frame (goat.jsonl, tracing), never echo the values.
                #[serde(
                    default,
                    skip_serializing_if = "Vec::is_empty",
                    with = "crate::serde_util::provider_env_patch"
                )]
                #[ts(optional, as = "Option<Vec<ProviderEnvironmentPatch>>")]
                #[schemars(with = "Vec<ProviderEnvironmentPatch>", length(max = 32))]
                environment: Vec<ProviderEnvironmentPatch>,
                /// Only add a new instance: refused with `conflict` / `instance_exists` when the id is taken in any letter
                /// case, where the frame would otherwise change that instance. A host without this field changes it.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(optional, as = "Option<bool>")]
                create_only: bool,
                /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Remove a user-added provider instance (extra account or ACP agent), its stored settings
            /// and its per-instance credentials. Refused for built-in default instances.
            DeleteProviderInstance {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// List or update Codex lifecycle hook trust and enablement (`hooks/list` + `config/batchWrite`).
            CodexHooks {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                request: crate::CodexHooksRequest,
                /// Target another Pen-linked machine (settings-scoped via `UiSettings`, thread-scoped via `UiThreadPanel`).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },

        }
    };
}
