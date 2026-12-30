//! ClientFrame variants (thread edits/memory split, part 1 of 2): thread edits, queue, bots and desktop screen relay.

macro_rules! client_frame_thread_edits {
    ($($variants:tt)*) => {
        client_frame_memory! {
            $($variants)*
            ArchiveThread {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                archived: bool,
                /// Machine that owns the thread; omitted for this host. Forwarded like `delete_thread`'s.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            #[serde(deserialize_with = "closed_regenerate_thread_title")]
            #[schemars(extend("additionalProperties" = false))]
            RegenerateThreadTitle {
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
            },
            /// Move a sidebar subtree on its owning machine. Explicit null moves it to top level.
            #[serde(deserialize_with = "closed_set_thread_parent")]
            #[schemars(extend("additionalProperties" = false))]
            SetThreadParent {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(with = "crate::ProjectText")]
                thread_id: ThreadId,
                #[schemars(with = "crate::serde_util::Nullable<crate::ProjectText>")]
                parent_thread_id: Option<ThreadId>,
                /// True, with a null parentThreadId, also cuts the thread off its parent or
                /// launcher: it reports there no more and no longer keeps it from being deleted.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                detach: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Move a thread and its side chats to a project of its machine, or to none with an
            /// explicit null (#7315). The working folder follows. Refused while a run is active and
            /// for a worktree thread.
            #[serde(deserialize_with = "closed_set_thread_project")]
            #[schemars(extend("additionalProperties" = false))]
            SetThreadProject {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(with = "crate::ProjectText")]
                thread_id: ThreadId,
                #[schemars(with = "crate::serde_util::Nullable<crate::ProjectText>")]
                project_id: Option<crate::ProjectId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            RenameThread {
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
                title: String,
            },
            /// Change engine settings or follow-up mode; written as `thread.changed`, applies from the
            /// next run.
            /// On a started thread, a `modelSelection` on another instance is a provider move (G16): the
            /// host writes `provider.switched` and hands the context off (see [crate::ProviderSwitched]),
            /// only when `providers.providerHandoff` is true and both instances support it. A move asked
            /// for during a run waits until the run ends; a second move while one is pending is refused
            /// with `conflict` / `handoff_pending`.
            ChangeThread {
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
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "known_followup_mode"
                )]
                #[ts(optional, as = "Option<FollowUpModeKnown>")]
                #[schemars(with = "Option<FollowUpModeKnown>")]
                follow_up_mode: Option<FollowUpMode>,
            },
            /// Workspace-specific change from v1 thread.metadata.update; stale guards refuse with
            /// conflict / stale_workspace. Kept separate so the existing change_thread remains unchanged.
            #[serde(deserialize_with = "closed_change_thread_workspace")]
            #[schemars(extend("additionalProperties" = false))]
            ChangeThreadWorkspace {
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
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                workspace_strategy: crate::WorkspaceStrategy,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nullable"
                )]
                #[ts(optional)]
                #[schemars(with = "Option<crate::AbsoluteWorktreePath>")]
                expected_worktree_path: Option<Option<crate::AbsoluteWorktreePath>>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nullable"
                )]
                #[ts(optional)]
                #[schemars(with = "Option<crate::GitRefName>")]
                expected_branch: Option<Option<crate::GitRefName>>,
            },
            /// Continue a thread on a healthier machine; result is threadOffload. The thread's machine plans
            /// again before it changes anything. Sending it again reads how far the move is.
            #[serde(deserialize_with = "closed_offload_thread")]
            #[schemars(extend("additionalProperties" = false))]
            OffloadThread {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                /// The thread's machine when it runs on another one.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                /// The machine the person saw the thread on; another one refuses the frame.
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                source_node_id: String,
                /// The machine the person was offered; refused when it no longer qualifies.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "String")]
                target_node_id: Option<String>,
                /// Give up an unfinished move. The target may already run the continuation.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                abandon: Option<bool>,
            },
            /// Lists what is below a thread, or deletes the finished threads named in `threads`; result is
            /// threadCleanup. `threadId` itself is never deleted. Without `threads` nothing changes.
            #[serde(deserialize_with = "closed_delete_finished_threads")]
            #[schemars(extend("additionalProperties" = false))]
            DeleteFinishedThreads {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                /// The threads' machine when they run on another one.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                /// The last answer's nextCursor. Only without `threads`.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                cursor: Option<ThreadId>,
                /// Delete exactly these, 1 to 50, each only while it is as the preview showed it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::thread_cleanup::read_targets"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<crate::ThreadCleanupTarget>", length(min = 1, max = 50))]
                threads: Option<Vec<crate::ThreadCleanupTarget>>,
                /// The person chose to delete threads whose folder holds unsaved work too.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                include_unsaved: Option<bool>,
            },
            /// Move a thread into a worktree; result is worktreeHandoff.
            #[serde(deserialize_with = "closed_handoff_worktree")]
            #[schemars(extend("additionalProperties" = false))]
            HandoffWorktree {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                /// The thread's machine when it runs on another one (host status `remoteThreadWorkspace`).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                branch: crate::GitRefName,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::GitRefName")]
                base_ref: Option<crate::GitRefName>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                start_from_origin: Option<bool>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                run_setup_script: Option<bool>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::ContinuationPrompt")]
                continuation_prompt: Option<crate::ContinuationPrompt>,
            },
            /// Replace the text of a queued input (`input.changed {text}`).
            EditQueued {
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
                input_id: InputId,
                text: String,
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
            /// Remove a queued input (`input.changed {cancelled: true}`).
            CancelQueued {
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
                input_id: InputId,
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
            /// Set the queue order; `inputIds` lists every queued input in the new order.
            ReorderQueued {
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
                input_ids: Vec<InputId>,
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
            /// Steer a queued input into the running turn (`input.changed {mode: steer}`).
            PromoteToSteer {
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
                input_id: InputId,
            },
            /// Create a member bot and its `bot` thread.
            CreateBot {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                name: String,
                purpose: String,
                face: BotFace,
                model_selection: ModelSelection,
                /// `BotProfile.approvedFallbacks`, checked as on `update_bot`.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                approved_fallbacks: Option<Vec<crate::ApprovedFallback>>,
                /// The bot thread's runtime mode (`BotProfile.runtimeMode`): absent leaves it
                /// unchanged. Applied to the bot's own thread like a runtime mode picked in its chat.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                runtime_mode: Option<crate::RuntimeMode>,
                /// Sets `BotProfile.finalConfirm` (default false = follow through).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                final_confirm: Option<bool>,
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
            /// Contains secrets: never log or persist this frame, including goat.jsonl and tracing.
            /// Electron main attaches as this host's desktop screen relay (P3-S; see
            /// [crate::screen_relay]). Live only. relayCredential is the separate credential the host
            /// minted and wrote only to host.json. The host answers with a command_result for reqId:
            /// ok, or an error whose reason is not_authorized (no or wrong credential, including a
            /// connection that only holds the UI token) or version_unsupported (version other than 2;
            /// any number is read so the host can say so; a client writes exactly 2). The frame is
            /// never echoed and never kept in the idempotency cache. One attachment per host: a newer
            /// one replaces the older, whose in-flight requests end unknown lost_channel.
            /// The desktop lists `permission_guide` when it can show the guide (packaged macOS);
            /// host_status.computerUsePermissionGuide turns true while such a desktop is attached.
            /// Capabilities are printable ASCII without spaces. Null is invalid.
            #[serde(deserialize_with = "closed_desktop_screen_attach")]
            #[schemars(extend("additionalProperties" = false))]
            DesktopScreenAttach {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(serialize_with = "screen_relay_version_out")]
                version: u8,
                epoch: crate::screen_relay::ScreenRelayEpoch,
                relay_credential: crate::screen_relay::ScreenRelayCredential,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::screen_relay::ScreenRelayMachine")]
                machine: Option<crate::screen_relay::ScreenRelayMachine>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::screen_relay::ScreenRelayCapabilities")]
                capabilities: Option<crate::screen_relay::ScreenRelayCapabilities>,
            },
            /// The desktop relay's answer to a [HostFrame::ScreenTabRequest] with the same id. Live
            /// only. outcome refused = nothing sent; unknown or a newer kind = possibly landed, never
            /// replayed.
            #[serde(deserialize_with = "closed_screen_tab_reply")]
            #[schemars(extend("additionalProperties" = false))]
            ScreenTabReply {
                id: crate::screen_relay::ScreenRelayRequestId,
                outcome: crate::screen_relay::ScreenTabOutcome,
            },
            /// Live only, never logged or replayed. Repeated ids after a reply receive the same reply.
            /// Shown says the prompt ran and the guide is open, never that the grant exists.
            /// already_granted is not sent today: the desktop cannot read the helper's grant.
            /// Refused proves nothing
            /// was sent; a newer outcome kind makes no such claim.
            #[serde(deserialize_with = "closed_permission_guide_reply")]
            #[schemars(extend("additionalProperties" = false))]
            PermissionGuideReply {
                id: crate::screen_relay::ScreenRelayRequestId,
                outcome: crate::screen_relay::PermissionGuideOutcome,
            },
            /// A desktop tab's state changed (P3-B's port state events), for the thread named by
            /// threadKey. Live only. The host drops an event whose tabRef.threadId is not threadKey's
            /// thread. Optional fields are absent-only (null is invalid).
            #[serde(deserialize_with = "closed_screen_tab_event")]
            #[schemars(extend("additionalProperties" = false))]
            ScreenTabEvent {
                thread_key: crate::screen_relay::ScreenRelayThreadKey,
                tab_ref: crate::screen_relay::ScreenTabRef,
                kind: crate::screen_relay::ScreenTabEventKind,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::screen_relay::ScreenTabController")]
                controller: Option<crate::screen_relay::ScreenTabController>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String")]
                #[schemars(length(max = 4096))]
                title: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String")]
                #[schemars(length(max = 4096))]
                url: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::screen_relay::ScreenTabReset")]
                reset: Option<crate::screen_relay::ScreenTabReset>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::screen_relay::ScreenTabNavPhase")]
                nav_phase: Option<crate::screen_relay::ScreenTabNavPhase>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                can_go_back: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                can_go_forward: Option<bool>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    with = "crate::serde_util::safe_u64_opt"
                )]
                #[ts(optional, as = "Option<u64>")]
                #[schemars(with = "u64")]
                surface_generation: Option<u64>,
            },
            /// Side-channel desktop relay frame reporting a captured PNG favicon for a bound tab
            /// and page origin. Bounded to <= 12 KiB, redacted in `Debug`, live-only, and never
            /// returned to screen cells or logged on turn items.
            #[serde(deserialize_with = "closed_screen_tab_favicon")]
            #[schemars(extend("additionalProperties" = false))]
            ScreenTabFavicon {
                thread_key: crate::screen_relay::ScreenRelayThreadKey,
                #[schemars(length(min = 1, max = 256))]
                tab_id: String,
                #[schemars(length(min = 1, max = 512))]
                origin: String,
                data_url: crate::screen_relay::SurfaceFaviconDataUrl,
            },
        }
    };
}
