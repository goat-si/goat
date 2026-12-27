//! `ClientFrame` variants, part 1 of 10: remote machines, fleet, phones, artifacts, storage cleanup, worktrees and live view. Each part appends its variants and passes
//! them on; the last part calls `client_frame_enum!` in `subscribe.rs`, which declares the enum.

macro_rules! client_frame_machines {
    ($($variants:tt)*) => {
        client_frame_settings_projects! {
            $($variants)*
            /// Fetch the remote machine's new-thread choices. This is a read and is retried afresh.
            #[serde(deserialize_with = "closed_open_machine")]
            #[schemars(extend("additionalProperties" = false))]
            GetMachineNewThreadOptions {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(with = "ClosedMachineRef")]
                machine: crate::MachineRef,
            },
            /// Locate a thread on this host or its bound peers.
            #[serde(deserialize_with = "closed_locate_thread")]
            #[schemars(extend("additionalProperties" = false))]
            LocateThread {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
            },
            /// Open a remote machine. R-D handles remote connections; until then it is unavailable.
            #[serde(deserialize_with = "closed_open_machine")]
            #[schemars(extend("additionalProperties" = false))]
            OpenMachine {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(with = "ClosedMachineRef")]
                machine: crate::MachineRef,
            },
            /// Set the remote machine stream interest; R-D applies the level and connection policy.
            #[serde(deserialize_with = "closed_set_machine_interest")]
            #[schemars(extend("additionalProperties" = false))]
            SetMachineInterest {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(with = "ClosedMachineRef")]
                machine: crate::MachineRef,
                level: MachineInterest,
            },
            /// Switch a remote machine on or off. Supported when its status includes `enabled`.
            #[serde(deserialize_with = "closed_set_machine_enabled")]
            #[schemars(extend("additionalProperties" = false))]
            SetMachineEnabled {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(with = "ClosedMachineRef")]
                machine: crate::MachineRef,
                enabled: bool,
            },
            /// Retry a supported bound remote machine immediately; advertised by its link status.
            #[serde(deserialize_with = "closed_retry_machine")]
            #[schemars(extend("additionalProperties" = false))]
            RetryMachine {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(with = "ClosedMachineRef")]
                machine: crate::MachineRef,
            },
            /// Subscribe to the entire live fleet snapshot, on subscribe and on change.
            #[serde(deserialize_with = "closed_subscribe_fleet")]
            #[schemars(extend("additionalProperties" = false))]
            SubscribeFleet {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
            },
            /// Subscribe to compact fleet summaries and incremental deltas (`fleet_summary` then `fleet_delta`).
            #[serde(deserialize_with = "closed_subscribe_fleet_summary")]
            #[schemars(extend("additionalProperties" = false))]
            SubscribeFleetSummary {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
            },
            /// Subscribe to every machine's provider limits (lane goat2_p6_fleet_usage): `fleet_usage` with
            /// every machine that has a reading, then `fleet_usage_delta` with only the machines whose
            /// readings changed or that left. Served when `host_status.fleetUsage` is true.
            #[serde(deserialize_with = "closed_subscribe_fleet_usage")]
            #[schemars(extend("additionalProperties" = false))]
            SubscribeFleetUsage {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
            },
            /// Subscribe to this machine's paired phones (R-D, docs/design/mesh-phones.md): `phones` with the whole list on
            /// subscribe and on every change, `phone_pairing` when a phone is waiting for the person, `phone_pairing_ended`
            /// for every pairing's outcome (answered here, answered in another window, expired, full). On every subscribe
            /// (a reconnect included) the host sends the whole list, then one phone_pairing for each pairing still waiting, so
            /// a client that drops its pending pairings when it subscribes and shows what follows neither loses nor repeats a
            /// code; a pairing that ended while the client was away is simply not replayed. Local UI socket
            /// only: refused on a Pen-delivered stream (peer or phone). A host that serves no phones answers
            /// `not_available`; host_status.phones says whether it does.
            #[serde(deserialize_with = "closed_subscribe_phones")]
            #[schemars(extend("additionalProperties" = false))]
            SubscribePhones {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
            },
            /// Subscribe to durable artifact changes on this host (capability [crate::ARTIFACTS_CAPABILITY],
            /// `host_status.artifacts`; GOAT Artifacts P1-B): one `artifact_updated` per committed create,
            /// update, promote or delete. Send it only to a host that advertises the capability; a host with
            /// the artifact store off answers `not_available`. A client that never subscribes never receives
            /// `artifact_updated`.
            #[serde(deserialize_with = "closed_subscribe_artifacts")]
            #[schemars(extend("additionalProperties" = false))]
            SubscribeArtifacts {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Subscribe to the latest whole cleanup report; absent report means none yet.
            #[serde(deserialize_with = "closed_subscribe_storage_cleanup")]
            #[schemars(extend("additionalProperties" = false))]
            SubscribeStorageCleanup {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
                /// Another Pen-linked machine's cleanup feed (only sent when `host_status.remoteStorage`
                /// is true: an older host drops the unknown field and would answer with its own feed).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Run a cleanup now. One run at a time: a request while a run is active joins it. Without
            /// `background` the answer waits for that run and carries its report (or its error); with
            /// `background` (only to a host whose `host_status.storageCleanupBackground` is true; older
            /// hosts refuse the field) it answers once the run is accepted, with the latest finished report
            /// and `storageCleanupRun`, and progress follows on the storage cleanup subscription.
            #[serde(deserialize_with = "closed_run_storage_cleanup")]
            #[schemars(extend("additionalProperties" = false))]
            RunStorageCleanup {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                background: bool,
                /// Run the cleanup on another Pen-linked machine (only sent when
                /// `host_status.remoteStorage` is true: an older host drops the unknown field and would
                /// clean itself). Clients send `background` with it; the run is followed on that
                /// machine's cleanup feed.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Move this host's idle threads into cold storage when `storageCompact` is advertised:
            /// the history before each thread's last checkpoint is sealed into a compressed segment
            /// and the tool output files its log names are packed into one compressed file. Every
            /// read returns the same bytes afterwards. A thread is idle once it has not changed for
            /// `minIdleDays` days (default 7; an archived one after one day, or after `minIdleDays`
            /// when that is shorter); a thread with an active run or an input being delivered is left
            /// alone. With `dryRun: true` nothing changes and only the idle threads are counted.
            /// Answered by `command_result` with `value.storageCompaction`. One pass runs at a time
            /// and each is bounded in time (`remaining` counts the idle threads it did not reach).
            /// Local UI connections only.
            #[serde(deserialize_with = "closed_compact_storage")]
            #[schemars(extend("additionalProperties" = false))]
            CompactStorage {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                dry_run: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "u32", range(max = 3650))]
                min_idle_days: Option<u32>,
                /// Instead of idle threads: remove the debug output build tools made in idle
                /// worktrees, by the same rules as the automatic cleanup. Not with "minIdleDays".
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                build_outputs: Option<bool>,
            },
            /// Seen records that the notice was shown; confirm starts removal. A stale preview answers conflict / preview_changed.
            /// `background` as on `run_storage_cleanup`: answer once the run is accepted instead of after it.
            #[serde(deserialize_with = "closed_respond_worktree_cleanup_preview")]
            #[schemars(extend("additionalProperties" = false))]
            RespondWorktreeCleanupPreview {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                preview_id: crate::storage_cleanup::CleanupPreviewId,
                response: crate::storage_cleanup::CleanupPreviewResponse,
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                background: bool,
            },
            /// Inventory is a read: identical requests rescan. Repo is an absolute path; absent scans all
            /// registered projects. An unknown or unregistered repo is invalid_request. Repo is capped at
            /// 4096 UTF-16 units; overlong paths are refused with a fixed invalid_request error.
            #[serde(deserialize_with = "closed_list_worktrees")]
            #[schemars(extend("additionalProperties" = false))]
            ListWorktrees {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::worktree_inventory::path::optional",
                    serialize_with = "crate::worktree_inventory::path::serialize_optional"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::ProjectText", extend("maxLength" = 4096))]
                repo: Option<crate::ProjectText>,
            },
            /// Refusals: busy and in_use (conflict); main_checkout, project_folder and unsaved_work
            /// and default_branch (failed_precondition); not_a_worktree and thread_not_found (not_found). Force overrides
            /// unsaved_work. Changed contents kept in trash are returned in recoverablePath. Path is capped
            /// at 4096 UTF-16 units; overlong paths are refused with a fixed invalid_request error.
            /// Exactly one of path and threadId is required (also on write); TypeScript cannot express this constraint here.
            #[serde(
                deserialize_with = "closed_remove_worktree",
                serialize_with = "write_remove_worktree"
            )]
            #[schemars(extend("additionalProperties" = false, "oneOf" = [{"required":["path"],"not":{"anyOf":[{"required":["threadId"]},{"required":["machine"]}]}}, {"required":["threadId"],"not":{"required":["path"]}}]))]
            RemoveWorktree {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(
                    default,
                    deserialize_with = "crate::worktree_inventory::path::optional"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::ProjectText", extend("maxLength" = 4096))]
                path: Option<crate::ProjectText>,
                #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                /// The thread's machine (host status `remoteRemoveWorktree`); only valid with threadId.
                #[serde(default, deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                force: Option<bool>,
                #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                delete_branch: Option<bool>,
                #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                delete_unsaved_branch: Option<bool>,
            },
            /// P5-09: removes a linked worktree's build output (the folders its inventory row lists in
            /// `buildArtifacts`; a build makes them again). Keyed: a same-key repeat replays the first
            /// answer. Refusals: busy and in_use (conflict); main_checkout and project_folder
            /// (failed_precondition); not_a_worktree (not_found). Path is capped at 4096 UTF-16 units.
            #[serde(deserialize_with = "closed_clean_worktree_build_artifacts")]
            #[schemars(extend("additionalProperties" = false))]
            CleanWorktreeBuildArtifacts {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(serialize_with = "crate::worktree_inventory::path::serialize")]
                #[schemars(with = "crate::ProjectText", extend("maxLength" = 4096))]
                path: crate::ProjectText,
            },
            /// A read: the same key asks again, without replay.
            #[serde(deserialize_with = "closed_get_thread_workspace_status")]
            #[schemars(extend("additionalProperties" = false))]
            GetThreadWorkspaceStatus {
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
            },
            /// Refusals: busy and snapshot_conflict -> conflict; not_a_worktree_thread -> failed_precondition; project_unavailable and thread_not_found -> not_found; git_failed, setup_failed, verify_failed -> internal or unavailable.
            #[serde(deserialize_with = "closed_restore_thread_workspace")]
            #[schemars(extend("additionalProperties" = false))]
            RestoreThreadWorkspace {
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
                mode: crate::storage_cleanup::WorkspaceRestoreMode,
            },
            /// Revert a thread's workspace to a recorded turn checkpoint, or undo the previous revert
            /// (`undo: true`). Answered by `command_result` with `value.checkpointRevert`.
            #[serde(deserialize_with = "closed_revert_checkpoint")]
            #[schemars(extend("additionalProperties" = false))]
            RevertCheckpoint {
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
                #[schemars(with = "u32")]
                turn: Option<u32>,
                restore_files: bool,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                undo: Option<bool>,
            },
            SubscribeProviders {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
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
            /// Start the inbox feed (docs/structure/71 I-1, v1 `DecisionFeed`): the host sends `inbox` with
            /// every open item and again on each change, whole or (with `acceptParts`) in parts.
            /// A read failure (the host could not read the open items after a bounded retry) sends an
            /// `error` frame for this `subId` with code `store_error`, and the subscription stays open (C5-30):
            /// the client keeps its previous list (dropping an unfinished snapshot, as on any `error` frame),
            /// the host keeps retrying while the subscription is open, and the next good list replaces the
            /// old one. v1 retried a failed read for as long as anyone watched (DecisionFeed.ts:126-136 @
            /// 916b5ccc1b2). The inbox is a whole-list feed, so it can recover in place; the attention feed
            /// is a cursor feed and ends on such a failure instead.
            /// Approval handoffs (`RequestKind::Handoff` open requests) are ordinary items in this list: GOAT 2
            /// has no separate `handoffs` list or `handoffsTotal` (v1 DecisionInbox.ts:618, capped at 200 by
            /// openApprovalHandoffs.ts:14); the list is bounded by parts instead.
            SubscribeInbox {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
                /// `true`: this client understands `inbox` frames with `part` (C5-20; absent-only, null is
                /// invalid). Absent or `false`: the host sends every `inbox` frame whole, as before, and
                /// never a `part`; an inbox too large for one frame (the host chooses its outgoing message
                /// limit; goat2-host uses [crate::limits::WS_MAX_CLIENT_MESSAGE_BYTES]) is never sent and
                /// never cut: the subscription gets an `error` frame for this `subId` (code
                /// `not_available`, sent once until a list fits again) and stays open, the client keeps its
                /// previous list, and the host sends the whole list again once one fits. A client that
                /// wants the list anyway unsubscribes and subscribes again with a new `subId` and
                /// `acceptParts: true`.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                accept_parts: Option<bool>,
            },
            /// Start the bot attention feed (docs/structure/71 I-2, v1 channel attention stream): `attention`
            /// frames carry events whose `sequence` is greater than `afterSequence` (all when absent).
            /// A sequence never repeats and only grows. Numbers may be skipped (after a restart the host
            /// skips unused reserved numbers), so a missing number alone is not a loss. Events the host no
            /// longer keeps (it keeps a bounded recent window) or dropped are reported as an `attention`
            /// frame's `gap` (C5-22); the host reports one only when an event was really lost past the
            /// subscription's position.
            SubscribeAttention {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    with = "crate::serde_util::safe_u64_opt"
                )]
                #[ts(optional, as = "Option<u64>")]
                #[schemars(with = "Option<u64>")]
                after_sequence: Option<u64>,
            },
            /// Start the settings feed: `settings` at subscribe and after each change.
            SubscribeSettings {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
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
            /// Start the usage ledger feed: sends `usage` on subscribe and whenever aggregated usage changes.
            SubscribeUsage {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
            },
            /// Subscribe to live preview frames for a thread's active desktop computer-use window or
            /// GOAT browser tab (port of v1 `DesktopFrames.ts` @ `916b5ccc1b2`). Captures only while
            /// subscribed and while the privacy/redaction gate is open; unsubscribing stops capture.
            SubscribePreviewFrames {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
                thread_id: ThreadId,
                /// The thread's machine when it runs on another one: this host subscribes there and relays
                /// its frames (host status `remotePreview`), latest-only, with that machine's Pause,
                /// Private and Stop applied before any queued picture. A host before it refuses the field.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// Which live surface to watch (`desktop` or `browser`); absent defaults to `desktop`.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::PreviewFrameSurface")]
                surface: Option<crate::PreviewFrameSurface>,
                /// Optional browser tab id when `surface == browser`; absent watches the thread's active tab.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::screen_relay::ScreenRelayTabId")]
                tab_id: Option<crate::screen_relay::ScreenRelayTabId>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "present_client_frame_id"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 256))]
                bundle_id: Option<String>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "present_client_frame_id"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 256))]
                target: Option<String>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                /// Above 960 only together with `frameCap`; without it the host clamps to 960.
                #[schemars(with = "u32", range(min = 16, max = 1920))]
                max_width: Option<u32>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                // Browser live view allows down to PREVIEW_FRAME_BROWSER_MIN_INTERVAL_MS (100 ms);
                // desktop CUA clamps to PREVIEW_FRAME_MIN_INTERVAL_MS (500 ms) in ViewerAsk::clamped.
                #[schemars(with = "u32", range(min = 100, max = 60000))]
                frame_interval_ms: Option<u32>,
                /// Lets browser frames be wider than 960 px (see [crate::PreviewFrameCap]); desktop
                /// computer-use frames ignore it, and so does a host before it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::PreviewFrameCap")]
                frame_cap: Option<crate::PreviewFrameCap>,
            },
            /// Explicitly take interactive control of a live-view surface (paired human UI/phone only;
            /// never reachable from MCP/agents). Auto-released on disconnect, revocation, or release.
            LiveViewTakeControl {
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
                surface: crate::PreviewFrameSurface,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::screen_relay::ScreenRelayTabId")]
                tab_id: Option<crate::screen_relay::ScreenRelayTabId>,
            },
            /// Release interactive control of a live-view surface ("Give back"), releasing held keys and
            /// mouse buttons and restoring agent access.
            LiveViewReleaseControl {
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
                surface: crate::PreviewFrameSurface,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::screen_relay::ScreenRelayTabId")]
                tab_id: Option<crate::screen_relay::ScreenRelayTabId>,
            },
            /// Dispatch one paired-person interactive input event while holding an active live-view
            /// takeover lease (`live_view_take_control`). Refused `not_in_control` otherwise.
            LiveViewInput {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                thread_id: ThreadId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                surface: crate::PreviewFrameSurface,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::screen_relay::ScreenRelayTabId")]
                tab_id: Option<crate::screen_relay::ScreenRelayTabId>,
                event: crate::LiveViewInputEvent,
            },
            /// Open a new browser tab or navigate the active browser tab for a thread from an
            /// interactive live-view surface (desktop remote browser panel, hosted web or a paired
            /// phone; never exposed to MCP/agents).
            LiveViewNavigate {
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
                #[schemars(with = "crate::screen_relay::ScreenRelayTabId")]
                tab_id: Option<crate::screen_relay::ScreenRelayTabId>,
                url: crate::screen_relay::ScreenRelayUrl,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                open_new_tab: Option<bool>,
            },
            /// Close one browser tab of a thread from an interactive live-view surface: the person
            /// closed its Browser tab in the right panel (desktop remote browser panel or hosted web)
            /// or on a paired phone; never exposed to MCP/agents. The host closes the real tab (the
            /// desktop relay or its own headless browser), ends any live-view control of it and tells
            /// every subscribed client through `browser_tab_owner` (`closed: true`). A tab already gone
            /// answers ok; a refusal answers an error and the tab stays open.
            LiveViewCloseTab {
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
                tab_id: crate::screen_relay::ScreenRelayTabId,
            },
            /// The person at this machine reads, pauses, resumes or cuts remote viewers' live-view
            /// control here (the "Remote viewer active" indicator). This machine's own UI only:
            /// phones and peers are refused `not_allowed`. Answer: `command_result` with
            /// `liveViewRemote`.
            #[serde(deserialize_with = "closed_live_view_remote_guard")]
            #[schemars(extend("additionalProperties" = false))]
            LiveViewRemoteGuard {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                action: crate::LiveViewRemoteGuardAction,
            },
        }
    };
}
