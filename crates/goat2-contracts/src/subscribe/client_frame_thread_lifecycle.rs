//! `ClientFrame` variants, part 7 of 10: requests, retry, settle, snooze, pins, deletion, machine trust, computer use and phones. Each part appends its variants and passes
//! them on; the last part calls `client_frame_enum!` in `subscribe.rs`, which declares the enum.

macro_rules! client_frame_thread_lifecycle {
    ($($variants:tt)*) => {
        client_frame_thread_edits_memory! {
            $($variants)*
            /// Answer an open request. For kind `resend` the outcome is `resend` or `dropped`.
            ResolveRequest {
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
                request_id: RequestId,
                #[serde(deserialize_with = "known_request_outcome")]
                #[ts(as = "RequestOutcomeKnown")]
                #[schemars(with = "RequestOutcomeKnown")]
                outcome: RequestOutcome,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                text: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                answers: Option<serde_json::Map<String, serde_json::Value>>,
                /// Kind `decision`: the chosen option id (with outcome `decided`). A typed answer is
                /// outcome `answered` with `text` and no `optionId` (host status `decisionFreeText`).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                option_id: Option<String>,
            },
            /// A person's short chat reply to the one approval card they see ("yes", "y", "approve",
            /// "승인", "허용", "응", "ㅇㅇ" accept; "no", "n", "deny", "reject", "거절", "취소" decline),
            /// sent instead of `send_input` only when the composer shows exactly one card that is
            /// eligible for a chat answer. The host answers that card once (`accept` or
            /// `decline`), starts no turn and grants nothing beyond this request. Refusals:
            /// `invalid_request` ("Approval card changed; tap the card to review.") when the
            /// binding no longer matches the thread's single open request or that request cannot
            /// be answered from chat; `not_allowed` for any caller other than the owner's local
            /// app or a listed owner phone; `invalid_params` for text that is not exactly one of
            /// the words above (send it with `send_input` as a normal message).
            SendChatApproval {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                #[schemars(length(max = 64))]
                text: String,
                chat_approval_binding: crate::ChatApprovalTargetBinding,
            },
            /// Retry without typing a new message: a workspace_preparation failure, or a run the host
            /// stopped because its provider did not recover (the card's providerWait is exhausted): that
            /// run's messages are sent again as follow-ups (once per run and message, so a repeated Retry
            /// sends nothing more) and the wait leaves the card. When supported, a thread outside those
            /// states is refused as failed_precondition / not_retryable.
            #[serde(deserialize_with = "closed_retry_thread")]
            #[schemars(extend("additionalProperties" = false))]
            RetryThread {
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
                /// Skip project setup for this retry only.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                skip_setup: Option<bool>,
                /// Run ID of the observed setup refusal; required by the host when skipping.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "RunId")]
                expected_run_id: Option<RunId>,
            },
            /// A person approves the setup script or `post-checkout` hook a refused workspace preparation
            /// showed (its `workspace_preparation` item's `setupScriptApproval`, reason `setup_script` or
            /// `worktree_hook`), then the preparation is retried (Approve & Run). The host records the
            /// approval only when `expectedRunId` is that refusal's run, `expectedDigest` is the digest
            /// it showed, and the script or hook still hashes to it; anything else is refused and nothing
            /// is approved. Person-only: never reachable from an agent's MCP tools or offered to a phone.
            /// With `machine` (host status `remoteWorktreeScripts`) the host forwards it to the thread's
            /// machine (`ui_thread_control.worktree_scripts/1`), which takes it only from an
            /// owner-trusted peer and applies the same run and digest fence.
            #[serde(deserialize_with = "closed_approve_worktree_script")]
            #[schemars(extend("additionalProperties" = false))]
            ApproveWorktreeScript {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                /// The thread's machine (host status `remoteWorktreeScripts`); omitted for this host.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// Run ID of the refusal item the person saw.
                expected_run_id: RunId,
                /// Lowercase SHA-256 hex the refusal showed.
                #[schemars(length(min = 64, max = 64), regex(pattern = r"^[0-9a-f]{64}$"))]
                expected_digest: String,
            },
            /// Reset the thread or bot conversation's active provider context window (`/clear` or
            /// Bot Session Reset). Stops any live run/session, clears the persisted `engineRef` and
            /// pending handoff, and appends a durable `session.cleared` divider without erasing prior
            /// transcript history.
            #[serde(deserialize_with = "closed_clear_session")]
            #[schemars(extend("additionalProperties" = false))]
            ClearSession {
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
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::SessionClearReason")]
                reason: Option<crate::SessionClearReason>,
                /// The thread's machine when it runs on another one: this host forwards the command there.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Rewind a thread's conversation to just before `targetRunId`, optionally restoring
            /// workspace files to the matching pre-turn checkpoint and/or submitting an edited
            /// prompt on the new sibling branch (`< 1/2 >`).
            #[serde(deserialize_with = "closed_rewind_branch")]
            #[schemars(extend("additionalProperties" = false))]
            RewindBranch {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                target_run_id: RunId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "String")]
                new_text: Option<String>,
                #[serde(default, skip_serializing_if = "Vec::is_empty")]
                #[ts(optional, as = "Option<Vec<crate::ChatAttachment>>")]
                attachments: Vec<crate::ChatAttachment>,
                #[serde(default, skip_serializing_if = "Vec::is_empty")]
                #[ts(optional, as = "Option<Vec<crate::ComposerContextRecord>>")]
                context_records: Vec<crate::ComposerContextRecord>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "u32")]
                restore_checkpoint_turn: Option<u32>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 64, max = 64))]
                expected_plan_hash: Option<String>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// The message whose text `newText` replaces: one run can carry several. Its quote goes with
                /// the new text. Send it only to a host with [crate::QUOTED_REPLY_CAPABILITY].
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::InputId")]
                edited_input_id: Option<crate::InputId>,
            },
            /// Switch a branched thread's active conversation head to the most recently active
            /// leaf in `targetRunId`'s subtree (`< 1/2 >` sibling navigation).
            #[serde(deserialize_with = "closed_switch_branch")]
            #[schemars(extend("additionalProperties" = false))]
            SwitchBranch {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                target_run_id: RunId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Thread actions are answered by command_result; their effects arrive as thread.changed.
            #[serde(deserialize_with = "closed_settle_thread")]
            #[schemars(extend("additionalProperties" = false))]
            SettleThread {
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
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "RunId")]
                expected_latest_run_id: Option<RunId>,
            },
            #[serde(deserialize_with = "closed_unsettle_thread")]
            #[schemars(extend("additionalProperties" = false))]
            UnsettleThread {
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
            /// A person takes over the tab or desktop an open `handoff` request holds (v1
            /// `PreviewHandoffs.ts` opening transition, :341-355). Repeatable and state-free: it writes
            /// no log line, never replays a cached reply (each call is checked afresh), and yields active
            /// agent screen/device control for the thread while keeping the handoff request open; its
            /// `clientRequestId` is reserved with its arguments, so another command reusing it is
            /// `idempotency_conflict`. Handing the screen back is `resolve_request {outcome: accept}`.
            /// Answered by `command_result` with `value.handoffTakeOver`, or the existing command reasons:
            /// `thread_not_found`, `request_not_found`, `invalid_request`, or `not_available` (disconnected
            /// remote machine).
            #[serde(deserialize_with = "closed_handoff_take_over")]
            #[schemars(extend("additionalProperties" = false))]
            HandoffTakeOver {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                request_id: crate::ids::RequestId,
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
            #[serde(deserialize_with = "closed_snooze_thread")]
            #[schemars(extend("additionalProperties" = false))]
            SnoozeThread {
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
                #[serde(deserialize_with = "valid_snooze_timestamp")]
                #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
                snoozed_until: String,
            },
            #[serde(deserialize_with = "closed_unsnooze_thread")]
            #[schemars(extend("additionalProperties" = false))]
            UnsnoozeThread {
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
            #[serde(deserialize_with = "closed_set_auto_settle")]
            #[schemars(extend("additionalProperties" = false))]
            SetAutoSettle {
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
                enabled: bool,
            },
            /// Pin a thread (v1 `thread.pin`, orchestrationV2.ts:2994-2999; Orchestrator.ts:3126-3140):
            /// written as `thread.changed {pinnedAt, pinOrderKey}`. Pinning a pinned thread changes nothing
            /// (it keeps its time and key). `orderKey` is the client's sort key (v1 fractional index); the
            /// host never invents one.
            PinThread {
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
                #[serde(
                    default,
                    with = "crate::serde_util::pin_order_key_opt",
                    skip_serializing_if = "Option::is_none"
                )]
                #[ts(optional, as = "Option<String>")]
                #[schemars(
                    with = "Option<String>",
                    length(min = 1, max = 128),
                    regex(pattern = r"\S")
                )]
                order_key: Option<String>,
            },
            /// Unpin a thread (v1 `thread.unpin`, orchestrationV2.ts:3000-3004): clears `pinnedAt` and
            /// `pinOrderKey`; unpinning an unpinned thread changes nothing.
            UnpinThread {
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
            /// Move a pinned thread (v1 `thread.pin.reorder`, orchestrationV2.ts:3005-3010): sets
            /// `pinOrderKey`.
            ReorderPinnedThread {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                #[serde(with = "crate::serde_util::pin_order_key")]
                #[ts(as = "String")]
                #[schemars(with = "String", length(min = 1, max = 128), regex(pattern = r"\S"))]
                order_key: String,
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
            /// Delete a thread: cancel its active runs and background subagents, then remove its folder
            /// and card-index row; card subscribers receive `card_removed`. Running work, children,
            /// bots and unarchived state do not prevent a person's deletion. A missing thread is
            /// `thread_not_found`. MCP agent deletion has its own restrictions. When 7-day soft-delete
            /// receipts are enabled (the default), `command_result.value.deleteReceipt` carries the
            /// recovery receipt so the UI can offer immediate Undo.
            ///
            /// With `machine` naming another machine, the host forwards the delete to that machine (a host
            /// that sends `host_status.remoteDeleteArchive`; the machine must advertise
            /// `ui_thread_control.delete_archive/1`, otherwise `remote_outdated`), which deletes under its
            /// own soft-delete setting. The answer then carries no `deleteReceipt`: the receipt lives on
            /// that machine and only that machine can restore it.
            #[serde(deserialize_with = "closed_delete_thread")]
            #[schemars(extend("additionalProperties" = false))]
            DeleteThread {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                /// Machine that owns the thread; omitted for this host.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// List non-expired, unrestored 7-day soft-delete recovery receipts on this host (owner
            /// scope `orchestration:read` per v1 RpcAuthorization.ts; allowed on local UI and
            /// owner-paired devices, refused for MCP agents and mesh peers). Answered by
            /// `command_result.value.deleteReceipts`.
            #[serde(deserialize_with = "closed_list_delete_receipts")]
            #[schemars(extend("additionalProperties" = false))]
            ListDeleteReceipts {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
            },
            /// Restore a soft-deleted thread from its 7-day recovery receipt (owner scope
            /// `orchestration:operate` per v1 RpcAuthorization.ts; allowed on local UI and
            /// owner-paired devices, refused for MCP agents and mesh peers). Answered by
            /// `command_result.value.threadId`; the restored card arrives on `subscribe_cards`.
            #[serde(deserialize_with = "closed_restore_deleted_thread")]
            #[schemars(extend("additionalProperties" = false))]
            RestoreDeletedThread {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                receipt_id: String,
            },
            /// Permanently remove a soft-delete recovery receipt and its on-disk snapshot before the
            /// 7-day retention window expires (owner scope `orchestration:operate` per v1
            /// RpcAuthorization.ts; allowed on local UI and owner-paired devices, refused for MCP
            /// agents and mesh peers). Answered by `command_result.value.purgedDeleteReceiptId`.
            #[serde(deserialize_with = "closed_purge_delete_receipt")]
            #[schemars(extend("additionalProperties" = false))]
            PurgeDeleteReceipt {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                receipt_id: String,
            },
            /// Forget a remote machine's identity binding (R-D; R-E's Machines "Forget device"). `nodeId` is a machine row's
            /// MachineRef.nodeId (its R-E device id); forget never moves a device id to another node (that is trust_machine).
            /// Its binding and cached entry (last card, last seen) are dropped, its link closes and its cards go with one
            /// machine-scoped reset; for five minutes only the Pen node that held it may bind it again, so its own next hello
            /// re-binds it and a refused node still dialing cannot take it in the gap. Forgetting an honest, currently linked
            /// device is allowed. Answered by command_result with an empty value; `not_available` on a host without the mesh
            /// (passing: a resend with the same clientRequestId runs again); code `not_found`, reason `machine_not_found` when
            /// no device id `nodeId` is bound (a refused Pen node id included), replayed like a success.
            #[serde(deserialize_with = "closed_forget_machine")]
            #[schemars(extend("additionalProperties" = false))]
            ForgetMachine {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(
                    length(min = 1, max = 256),
                    regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
                )]
                node_id: String,
            },
            /// Trust a refused machine (R-D; R-E shows the identity alert's holder row and asks for an explicit confirmation
            /// first): bind `deviceId`, the bound device the person saw on the alert (its `holder`), to the refused Pen node
            /// `penNodeId`. The former holder loses its link and cards (one machine-scoped reset) and is refused, with an
            /// identity alert, on its next hello; the trusted node's alert clears and its next hello links it under that
            /// device id. The host answers code `conflict`, reason `identity_changed` when the node no longer claims that
            /// device id or the binding is no longer the one shown (a transfer never runs on stale information); code
            /// `not_found`, reason `machine_not_found` when no identity alert exists for `penNodeId`. `deviceId` must currently
            /// be bound to another Pen node (the alert's `holder`); otherwise (the device id is unbound, or the alert has no
            /// holder: a node that switched device ids, or a full table) the answer is `conflict` / `identity_changed`: such an
            /// alert cannot be trusted, and the recovery is forget_machine on that machine's own device row; `not_available` (passing)
            /// on a host without the mesh. Success: command_result with an empty value. Deduplicated by clientRequestId.
            #[serde(deserialize_with = "closed_trust_machine")]
            #[schemars(extend("additionalProperties" = false))]
            TrustMachine {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(regex(pattern = r"^[a-z2-7]{26}$"))]
                pen_node_id: String,
                #[schemars(
                    length(min = 1, max = 256),
                    regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
                )]
                device_id: String,
            },
            /// Fleet > Routing on another Pen-linked machine (only sent with `machine`, when
            /// `host_status.remoteFleetRouting`): one Remote MCP Connect step of that machine, the same as its
            /// local `/api/fleet/remote-mcp/*` route of that name. Answer: `command_result` with `fleetRouting`
            /// (that route's JSON; a new client token once, never kept). Closed; never echoes input.
            #[serde(deserialize_with = "closed_fleet_routing")]
            #[schemars(extend("additionalProperties" = false))]
            FleetRouting {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                request: crate::FleetRoutingRequest,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Settings > Devices on another Pen-linked machine (only sent when
            /// `host_status.remoteDevices`): one step of that machine's device service, the same as its local
            /// `/api/device/*` route of that name. Answer: `command_result` with `deviceSettings` (that route's JSON). Reads
            /// run again on a repeat; setup changes are keyed writes. Closed; never echoes input.
            #[serde(deserialize_with = "closed_device_settings")]
            #[schemars(extend("additionalProperties" = false))]
            DeviceSettings {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                request: crate::DeviceSettingsRequest,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Read this host's computer-use permissions for Settings > Permissions (C5-38; P3-U serves
            /// it, macOS first). Answer: `command_result` with `computerUsePermissions`, or `not_available`
            /// (passing) where `host_status.computerUsePermissions` is not true. A read: the host asks the
            /// driver each time, a repeat with the same `clientRequestId` asks again and is never replayed.
            /// Closed, with one fixed error that never echoes input. With `machine` (only when
            /// `host_status.remoteComputerUse`) it reads that Pen-linked machine's permissions instead;
            /// granting them still happens at that machine's screen.
            #[serde(deserialize_with = "closed_computer_use_permissions")]
            #[schemars(extend("additionalProperties" = false))]
            ComputerUsePermissions {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Settings > Computer use for another Pen-linked machine.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Install the pinned, SHA-256 verified computer use driver on this host (Settings >
            /// Computer use > Install driver), the same step as `goat2 computer-use install-driver` there.
            /// Offered where `computerUsePermissions.driverState` is `not_installed`. Idempotent: an
            /// installed, verified driver is verified again and kept. It never turns computer use on and
            /// never grants an OS permission. Answer: `command_result` with `computerUseDriverInstall`;
            /// refused with `not_available` where this host cannot install one. A keyed write for UI
            /// clients only: never offered to agents, desktop-only for phones. With `machine` (only when
            /// `host_status.remoteComputerUse`) it installs on that Pen-linked machine, with the same
            /// trust as starting a thread there. Closed, with one fixed error that never echoes input.
            #[serde(deserialize_with = "closed_computer_use_install_driver")]
            #[schemars(extend("additionalProperties" = false))]
            ComputerUseInstallDriver {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Settings > Computer use for another Pen-linked machine.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Reserved read: identical repeats rerun, never replay. Other commands or arguments under
            /// the key yield idempotency_conflict. Answer: computerUseApps, or not_available.
            #[serde(deserialize_with = "closed_list_computer_use_apps")]
            #[schemars(extend("additionalProperties" = false))]
            ListComputerUseApps {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                /// The thread's machine when it runs on another Pen-linked machine (Settings > Computer use
                /// for that machine; `host_status.remoteComputerUse`).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Reserved read for the composer `@` picker: lists running GUI apps (plus visible window
            /// titles only when already permitted without triggering any OS TCC prompt) and installed
            /// desktop apps, annotated with `alwaysAllowed` for the optional `threadId` and
            /// `computerUseEnabled`. Identical repeats rerun, never replay. Answer: `desktopApps`, or
            /// `not_available` where `host_status.desktopApps` is not true.
            #[serde(deserialize_with = "closed_list_desktop_apps")]
            #[schemars(extend("additionalProperties" = false))]
            ListDesktopApps {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
            },
            /// Keyed write for UI clients only: never exposed to MCP or agents; the phone router's
            /// R-D slice 4 allow list must deny it unless the owner widens it. Revoking an absent grant
            /// succeeds. Answer computerUseApps contains the list after revoke. An unknown thread returns
            /// not_found / thread_not_found; malformed or out-of-bounds frames are bad_frame without echoing input.
            /// Always allow has no expiry and only person-started runs inherit it. P3-U records an engine-origin
            /// approval opened and resolved Withdrawn in one append, audit row "Always allow revoked: <app>".
            /// Both approval and revoke request.opened records carry the exact card name in computerUseApp.app;
            /// scans use that structured identity, never the clamped summary, and a Withdrawn revoke supersedes
            /// earlier AcceptForSession for that app. A running engine drops the app immediately.
            #[serde(deserialize_with = "closed_revoke_computer_use_app")]
            #[schemars(extend("additionalProperties" = false))]
            RevokeComputerUseApp {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                #[schemars(
                    length(min = 1, max = 256),
                    regex(
                        pattern = r"^[^\s\x00-\x1f\x7f-\x9f\u2028\u2029]([^\x00-\x1f\x7f-\x9f\u2028\u2029]*[^\s\x00-\x1f\x7f-\x9f\u2028\u2029])?$"
                    )
                )]
                app: String,
                /// The thread's machine when it runs on another Pen-linked machine (Settings > Computer use
                /// for that machine; `host_status.remoteComputerUse`).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Person-only UI command: immediately halts all active computer-use sessions and leases on
            /// this host (or on `machine`, when forwarded by an owner-trusted full peer) until a person
            /// explicitly resumes computer use. Refused on agent, MCP, and non-full-peer surfaces.
            #[serde(deserialize_with = "closed_stop_computer_use")]
            #[schemars(extend("additionalProperties" = false))]
            StopComputerUse {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::computer_use_permissions::read_control_reason_opt"
                )]
                #[ts(optional)]
                #[schemars(
                    with = "String",
                    length(min = 1, max = 512),
                    regex(pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]+$")
                )]
                reason: Option<String>,
                /// Target machine when stopping computer use on another linked peer instead of this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Person-only UI command: explicitly resumes computer use on this host (or on `machine`,
            /// when forwarded by an owner-trusted full peer) after an emergency stop. Refused on agent,
            /// MCP, phone, and non-full-peer surfaces.
            #[serde(deserialize_with = "closed_resume_computer_use")]
            #[schemars(extend("additionalProperties" = false))]
            ResumeComputerUse {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Target machine when resuming computer use on another linked peer instead of this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// "Pair a device" (R-D; R-E's Settings > Machines): a new Pen service invite for this machine, answered by
            /// command_result with value.phoneInvite {inviteId, qr, expiresAt}. It replaces this machine's live invite (one
            /// at a time; the old QR stops pairing). Code `resource_exhausted`, reason `phones_full` when MAX_PHONES (8)
            /// phones are listed. The QR text carries the invite secret: local UI socket only (refused on a Pen-delivered
            /// stream, not an MCP entry), never logged and never echoed. `not_available` (passing) on a host that serves no
            /// phones. Authority: the person at this machine's local UI (never a Pen-delivered stream or an MCP caller); the host
            /// logs it as the local UI's, without the QR. Deduplicated by clientRequestId without keeping the secret for a
            /// replay: a resend with the same clientRequestId is refused with code `conflict`, reason
            /// `invite_already_created` (fixed text, never the QR) and makes no second invite, so the QR already shown stays
            /// valid until it expires or a later call replaces it; a client that lost the answer sends a new clientRequestId
            /// to get a fresh invite (lane C P1). That refusal holds only while the host's dedupe entry for the key lives
            /// (the cache is bounded and in memory): once it is gone (evicted, or the host restarted) a same-key resend makes
            /// a fresh invite that replaces the earlier one, so the earlier QR stops pairing. The QR is never replayed. A
            /// client uses a new clientRequestId for every "Pair a device". `invite_already_created` means an invite was made,
            /// or is being made, by the first request with that key: when that first request then fails, its own refusal
            /// replaces the reservation and a resend runs again.
            #[serde(deserialize_with = "closed_create_phone_invite")]
            #[schemars(extend("additionalProperties" = false))]
            CreatePhoneInvite {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
            },
            /// The person's answer to a phone_pairing after comparing the six-digit code with the phone (R-D). Accept lists
            /// the phone (the Pen client list changes and the phone's pairing gets its answer); decline refuses it. Local UI
            /// socket only, and only for a pairing still waiting on the current invite. Code `conflict`, reason
            /// `already_answered` when it was answered (here or in another window); code `not_found`, reason
            /// `pairing_not_found` when no such pairing waits (expired or replaced); code `resource_exhausted`, reason
            /// `phones_full` when accepting would list a ninth phone. Every outcome also ends the pairing with
            /// phone_pairing_ended. Success: command_result with an empty value; deduplicated by clientRequestId.
            #[serde(deserialize_with = "closed_answer_phone_pairing")]
            #[schemars(extend("additionalProperties" = false))]
            AnswerPhonePairing {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(serialize_with = "crate::phone::write_phone_id")]
                #[schemars(regex(pattern = r"^[a-z2-7]{26}$"))]
                pairing_id: String,
                accept: bool,
            },
            /// Revoke this machine's live invite (R-D slice 4; R-E's Cancel, and leaving the pairing dialog): the QR stops
            /// pairing at once (Pen service.invite.cancel) and every pairing still waiting on it ends with phone_pairing_ended,
            /// outcome `expired`. An inviteId that is not the live invite (expired, replaced or cancelled already) changes
            /// nothing and succeeds (cancelling is idempotent); a phone already listed stays listed (remove_phones removes it).
            /// Local UI socket only. `not_available` (passing) on a host that serves no phones. Success: command_result with an
            /// empty value; deduplicated by clientRequestId.
            #[serde(deserialize_with = "closed_cancel_phone_invite")]
            #[schemars(extend("additionalProperties" = false))]
            CancelPhoneInvite {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(serialize_with = "crate::phone::write_invite_id")]
                #[schemars(regex(pattern = r"^[A-Za-z0-9_-]{16}$"))]
                invite_id: String,
            },
            /// Remove phones from this machine (R-D; R-E's row "Remove" and "Revoke all others" send one frame): each listed
            /// phone's key leaves the Pen client list in one change and its open streams close at once. A lost phone's revoke
            /// is this command, and it never fails toward keeping access: the phones are dropped and their streams closed even
            /// when the list cannot be saved, and the save failure is reported after (code `internal`, reason
            /// `phones_not_saved`). When the Pen node does not take the smaller list (unreachable or refused), the phones are
            /// still dropped here and refused by this host's phone router, the host keeps sending the list until the node takes
            /// it, and the command answers code `unavailable`, reason `phones_not_revoked_at_node`, retryable, passing (a
            /// resend runs again and reports the node's state then). When the node does not take the list and the save fails
            /// too, the answer is `phones_not_revoked_at_node` (access before the file; the next list change saves the whole
            /// list). Ids not listed are ignored (removing is idempotent).
            /// Local UI socket only. Success: command_result with an empty value; deduplicated by clientRequestId.
            #[serde(deserialize_with = "closed_remove_phones")]
            #[schemars(extend("additionalProperties" = false))]
            RemovePhones {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(
                    length(min = 1, max = 8),
                    extend("uniqueItems" = true, "items" = {"type": "string", "pattern": "^[a-z2-7]{26}$"})
                )]
                #[serde(serialize_with = "crate::phone::write_phone_ids")]
                phone_ids: Vec<String>,
            },
        }
    };
}
