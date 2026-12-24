//! `HostFrame` variants, part 3 of 3: VCS/git/PR updates, errors, ping, command result, bots, terminals,
//! workspace watch, screen relay, permission guides, computer use, appearance, keybindings, preview frames and live view.
//! Passes the accumulated variants to `host_frame_enum!` in `subscribe.rs`, which declares the enum.

macro_rules! host_frame_vcs_runtime {
    ($($variants:tt)*) => {
        host_frame_enum! {
            $($variants)*
            /// Answer to [ClientFrame::VcsCommits].
            VcsCommits {
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                req_id: String,
                thread_id: ThreadId,
                list: crate::vcs::LocalGitCommitList,
            },
            /// Answer to [ClientFrame::VcsDiff] (lane P3-D).
            VcsDiff {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                req_id: String,
                thread_id: ThreadId,
                diff: crate::vcs::DiffList,
            },
            /// Answer to [ClientFrame::VcsPatch] (lane P3-D).
            VcsPatch {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                req_id: String,
                thread_id: ThreadId,
                patch: crate::vcs::DiffPatch,
            },
            /// Answer to [ClientFrame::VcsDiffFileContents].
            VcsDiffFileContents {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                req_id: String,
                thread_id: ThreadId,
                contents: crate::vcs::DiffFileContents,
            },
            /// Answer to [ClientFrame::CheckpointRestore].
            CheckpointRestore {
                req_id: String,
                thread_id: ThreadId,
                answer: crate::CheckpointRestoreAnswer,
            },
            /// Answer to [ClientFrame::CheckpointRedo].
            CheckpointRedo {
                req_id: String,
                thread_id: ThreadId,
                answer: crate::CheckpointRestoreAnswer,
            },
            /// Live phase and hook progress emitted while [ClientFrame::GitRunAction] is executing.
            GitActionProgress {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                req_id: String,
                cwd: String,
                action: crate::GitStackedAction,
                event: crate::GitActionProgressEvent,
            },
            /// A refusal or failure tied to a subscription (`subId`) or a request (`reqId`). Codes include
            /// `payload_too_large` (C5-28): the frame for that subscription would have been over
            /// [crate::limits::HOST_FRAME_MAX_BYTES], so it was not sent; the subscription stays open.
            Error {
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                sub_id: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                req_id: Option<String>,
                code: String,
                message: String,
            },
            /// Sent every [crate::limits::PING_INTERVAL_SECS] seconds.
            Ping { at: String },
            /// The answer to `client_ping`: its `id` and `clientTsMs`, and this host's wall clock.
            ClientPong {
                id: u32,
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64", range(max = 9007199254740991u64))]
                client_ts_ms: u64,
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64", range(max = 9007199254740991u64))]
                host_ts_ms: u64,
            },
            /// The one reply to every command frame: `ok` with `value`, or not `ok` with `error`.
            CommandResult {
                req_id: String,
                ok: bool,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                value: Option<CommandValue>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                error: Option<CommandError>,
            },
            /// A bot was created or changed (on the `subscribe_cards` stream).
            BotChanged {
                sub_id: String,
                bot: Box<BotProfile>,
            },
            /// A bot was removed (on the `subscribe_cards` stream).
            BotRemoved { sub_id: String, bot_id: BotId },
            /// A bot's work rows changed (on the `subscribe_cards` stream; host work ledger).
            BotWorkChanged {
                sub_id: String,
                bot_id: BotId,
                rows: Vec<crate::bot::BotWorkRow>,
            },
            /// Proactive Bot status or latest briefing changed (on the `subscribe_cards` stream).
            ProactiveChanged {
                sub_id: String,
                status: Box<crate::ProactiveStatusSnapshot>,
            },
            /// Terminal output. `cursor.position` is the buffer position after this frame; frames of one
            /// subscription are contiguous unless `gap` (older output was dropped, or the client fell behind)
            /// or `reset` (a new attach: clear the view first). `data` never splits a UTF-8 character; bytes
            /// that are not UTF-8 arrive as U+FFFD, so `data`'s length is not a byte count. `seq` (only on a
            /// connection granted [crate::TERMINAL_SEQ_CAP]) is the newest event of the attach this frame
            /// reaches: it never decreases inside one attach, and one event can span several frames.
            TerminalOutput {
                sub_id: String,
                terminal_id: String,
                cursor: crate::terminal::TerminalCursor,
                data: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                gap: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                reset: Option<bool>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    with = "crate::serde_util::safe_u64_opt"
                )]
                #[ts(optional, as = "Option<u64>")]
                #[schemars(with = "u64", range(max = 9007199254740991u64))]
                seq: Option<u64>,
            },
            /// The terminal's attach ended; its output stays readable. Sent once per attach. After `signaled`
            /// the subscription stays open and continues with the new shell (`terminal_output` with `reset`);
            /// if the core gives up instead, a second `terminal_exited` carries the final reason. `finalSeq`
            /// (granted like `terminal_output.seq`) is the end's own event number: every output of the
            /// attach has a lower `seq` and was sent before this frame.
            TerminalExited {
                sub_id: String,
                terminal_id: String,
                reason: crate::terminal::TerminalExitReason,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                exit_code: Option<i32>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                signal: Option<i32>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    with = "crate::serde_util::safe_u64_opt"
                )]
                #[ts(optional, as = "Option<u64>")]
                #[schemars(with = "u64", range(max = 9007199254740991u64))]
                final_seq: Option<u64>,
            },
            /// The terminal's grid (only on a `subscribe_terminal` with `resizeNotifications`): sent once
            /// for each attach the subscription follows (and again after it fell behind), then whenever
            /// the grid changes, whoever changed it, the subscription's own client included. A viewer draws
            /// at most this grid; it does not send a resize back because of it.
            TerminalResized {
                sub_id: String,
                terminal_id: String,
                cols: u16,
                rows: u16,
                /// Whether this host's core attach leads sizing. Absent for legacy cores.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                leads: Option<bool>,
            },
            /// Full lifecycle and program snapshot on attach, activity change, recovery and exit.
            /// A missing programState clears the last report.
            TerminalStatus {
                sub_id: String,
                terminal_id: String,
                status: crate::terminal::TerminalWireStatus,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                program_state: Option<crate::terminal::TerminalProgramState>,
                live: bool,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                exit_code: Option<i32>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                signal: Option<i32>,
            },
            /// The subscription continued an existing attach (`terminal_resume`). `resumed` is false
            /// when this view did not already hold that attach's cursor.
            TerminalResume {
                sub_id: String,
                terminal_id: String,
                cursor: crate::terminal::TerminalCursor,
                resumed: bool,
            },
            /// `subscribe_workspace`: these folders are now watched (v1 `fileWatchResync` ready signal).
            /// A folder listed before this frame may have changed in between, so the client reads each
            /// one again. `failed` names folders that could not be watched (gone, or not a folder).
            WorkspaceWatching {
                sub_id: String,
                directories: Vec<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                failed: Option<Vec<String>>,
            },
            /// Watched folders whose listing may have changed (an entry added, removed or renamed, or a
            /// `.gitignore` beside them edited), coalesced. `overflow`: the OS dropped events, so every
            /// watched folder should be read again.
            WorkspaceChanged {
                sub_id: String,
                directories: Vec<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                overflow: Option<bool>,
            },
            /// Ask the attached desktop relay to act on a thread's tabs (P3-S; see
            /// [crate::screen_relay]). Sent only to the connection that attached with the relay
            /// credential. Live only: never logged, never in replay or resync. threadKey comes from the
            /// screen cell's run, never from cell input. budgetMs is the time the cell had left when the
            /// host wrote the frame and deadlineAtMs that moment in Unix ms of the host's wall clock. The
            /// desktop's deadline runs on its own monotonic clock from the frame's arrival: arrival plus
            /// the smaller of budgetMs and the wall-clock time left to deadlineAtMs, so deadlineAtMs can
            /// only shorten it and a later wall-clock step changes nothing; a wall clock that disagrees by
            /// more than the budget (more time left than budgetMs) fails closed. Past the deadline the
            /// desktop refuses (expired, nothing sent), checked before dispatch and again right before the
            /// browser or renderer acts, so nothing lands after the cell gave up.
            ScreenTabRequest {
                id: crate::screen_relay::ScreenRelayRequestId,
                thread_key: crate::screen_relay::ScreenRelayThreadKey,
                budget_ms: u32,
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64", range(max = 9007199254740991u64))]
                deadline_at_ms: u64,
                request: crate::screen_relay::ScreenTabRequest,
                /// The person's agent browser policy when the host wrote this frame (Track 6A-2). The desktop
                /// installs it before serving unless it already holds a newer generation; a frame whose policy is
                /// missing or malformed is refused params_not_allowed and never replaces the installed policy.
                browser_policy: crate::screen_relay::ScreenBrowserPolicy,
            },
            /// The person's agent browser policy changed, or a desktop just attached (Track 6A-2). Live only, never
            /// logged or replayed; sent only to an attachment that listed "blocked_browser_hosts". The desktop
            /// installs it into its agent egress guard at once (a lower generation than the installed one is
            /// ignored; the floor resets on each attach), then closes agent tabs the policy no longer allows. No reply.
            ScreenBrowserPolicy {
                policy: crate::screen_relay::ScreenBrowserPolicy,
            },
            /// The cell that sent the [HostFrame::ScreenTabRequest] with this id stopped waiting for it
            /// (Stop, private mode, the cell ended), so its action must not start now. Live only, never
            /// logged or replayed; sent only to the attachment the request was written to, at most once
            /// per id, and only after the request frame. The desktop checks it synchronously right before
            /// each step that could act on the page and refuses the rest (nothing sent). A step already
            /// dispatched stays as it is: the host reports that request as unknown_outcome, never as
            /// not sent. An id the desktop no longer knows is ignored; no reply.
            #[serde(deserialize_with = "closed_screen_tab_cancel")]
            #[schemars(extend("additionalProperties" = false))]
            ScreenTabCancel {
                id: crate::screen_relay::ScreenRelayRequestId,
            },
            /// Ask the attached desktop relay, never a UI subscription, to show one macOS guide.
            /// Live only, never logged or replayed. Sent only when the current attachment listed
            /// "permission_guide"; without a desktop or capability the host sends no frame and the
            /// agent call answers computer_use_permission_missing, nothing sent, with its existing next
            /// step. The needs-you card names both switches and advises removing and re-adding a stale grant.
            /// The host requests accessibility first, then screen_recording after its own recheck sees
            /// accessibility granted. The host calls the helper's permissions method with prompt=true
            /// before or together with the guide; the helper raises the macOS prompt. The desktop only
            /// shows the guide. A new guide replaces
            /// the open one, and the replaced id counts as closed.
            ///
            /// target names the helper app, never a renderer-supplied path. In Dev it is in
            /// <desktop's running bundle>/Contents/Helpers/<helper name>.app. The desktop checks its
            /// resolved real path lies inside its own running bundle without symlink escape and ends in
            /// .app. Later, when the desktop knows it, the fixed Developer ID install path
            /// <desktop state dir>/computer-use-helper/<helper name>.app is also accepted; nothing sends
            /// that path yet. Anything else is refused not_authorized.
            /// budgetMs and deadlineAtMs follow ScreenTabRequest: arrival plus the smaller of budgetMs
            /// and wall-clock time left, measured thereafter on the desktop's monotonic clock. A clock
            /// disagreement beyond the budget fails closed; check again immediately before acting.
            #[serde(deserialize_with = "closed_show_permission_guide")]
            #[schemars(extend("additionalProperties" = false))]
            ShowPermissionGuide {
                id: crate::screen_relay::ScreenRelayRequestId,
                budget_ms: u32,
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64", range(max = 9007199254740991u64))]
                deadline_at_ms: u64,
                permission: crate::screen_relay::PermissionGuidePermission,
                target: crate::screen_relay::PermissionGuideTarget,
            },
            /// Live only. The host sends this when check_permissions sees the grant or the needs-you
            /// request ends (declined, expired, answered). The desktop closes only if id is still open;
            /// idempotent, no reply. The desktop cannot read the helper's grant, so the host closes it. Sent only
            /// to the current attachment with "permission_guide".
            #[serde(deserialize_with = "closed_close_permission_guide")]
            #[schemars(extend("additionalProperties" = false))]
            ClosePermissionGuide {
                id: crate::screen_relay::ScreenRelayRequestId,
            },
            /// Pull request snapshot emitted to `subscribe_pull_request` subscribers (P3-G): initial read,
            /// immediate refresh after push/PR creation, and periodic check/detail polling while open.
            PullRequestChanged {
                sub_id: String,
                detail: Box<crate::PullRequestDetail>,
            },
            /// Live Git status snapshot emitted to `subscribe_vcs_status` subscribers on initial read,
            /// local `.git/` / worktree changes, and ref-moving upstream refreshes. `revision` is a
            /// monotonic per-repo counter incremented on every real local FS / `.git/` change (including
            /// same-line-count edits) and on ref-moving upstream refreshes.
            VcsStatusChanged {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                sub_id: String,
                cwd: String,
                /// Monotonic revision counter (at most [crate::limits::MAX_SAFE_WIRE_INTEGER]).
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64", range(max = 9007199254740991u64))]
                revision: u64,
                /// What triggered this frame (`snapshot`, `local`, or `remote`). Absent-only for forward
                /// compatibility.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::VcsStatusUpdateKind")]
                update_kind: Option<crate::VcsStatusUpdateKind>,
                status: Box<crate::GitStatusResult>,
            },
            /// Live current-branch snapshot emitted to `subscribe_vcs_branch` subscribers on initial read
            /// and whenever HEAD switches branches, detaches, or enters/leaves a Git repository.
            VcsBranchChanged {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                sub_id: String,
                cwd: String,
                #[serde(deserialize_with = "crate::serde_util::required_nullable")]
                #[schemars(with = "crate::serde_util::Nullable<String>")]
                ref_name: Option<String>,
                is_repo: bool,
            },
            /// Monotonic pull request refresh epoch emitted to `subscribe_pull_request_refreshes`
            /// subscribers when PR links, watches, or forge caches invalidate.
            PullRequestRefreshes {
                sub_id: String,
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64", range(max = 9007199254740991u64))]
                epoch: u64,
            },
            /// Live host-wide computer-use control state pushed on WebSocket connect and whenever
            /// emergency stop or explicit resume changes state.
            ComputerUseState {
                emergency_stopped: bool,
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
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    with = "crate::serde_util::safe_u64_opt"
                )]
                #[ts(optional, as = "Option<u64>")]
                #[schemars(with = "u64", range(max = 9007199254740991u64))]
                stopped_at: Option<u64>,
            },
            /// Live client appearance settings (`<dataDir>/settings/client.json`) pushed to connected
            /// local UI WebSocket clients whenever `AppearanceStore` mutates (for example via
            /// `appearance.theme_set` or `machine.color_set`).
            AppearanceUpdated {
                appearance: Box<crate::ClientAppearanceSettings>,
            },
            /// This machine's custom keyboard shortcuts (`<dataDir>/keybindings.json`, in file order), pushed to
            /// every connected local UI WebSocket client after each saved change (`keybindings_save` from any
            /// window), so every open window recompiles its shortcuts. Not sent at connect: read with
            /// `keybindings_get`.
            KeybindingsUpdated { rules: Vec<crate::KeybindingEntry> },
            /// A sign-in this machine runs changed state (started, finished, failed, cancelled or
            /// signed out), pushed at once to this machine's own UI sockets so an open Settings page
            /// shows the result without a reload. Never sent to phones or peers. It carries no
            /// account, server or token data: a client reads the status again (`kind` says which).
            SignInChanged { kind: crate::SignInChangeKind },
            /// Live desktop computer-use or browser preview frame or unavailability reason for a
            /// `subscribe_preview_frames` subscription (port of v1 `PreviewSessionFrameEvent` @ `916b5ccc1b2`).
            PreviewFrame {
                sub_id: String,
                thread_id: ThreadId,
                event: crate::PreviewFrameEvent,
            },
            /// Unsolicited notification when a viewer's active live-view control lease changes or is
            /// revoked externally (e.g. tab closed, desktop takeover, or disconnect cleanup).
            LiveViewControlChanged {
                control: crate::LiveViewControlState,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                machine: Option<crate::MachineRef>,
            },
            /// Remote viewers' live-view control on this machine changed (a phone or another machine
            /// took or lost control, or the person here paused, resumed or cut it). Sent only to this
            /// machine's own UI sockets, never to phones or peers; read the current state with
            /// `live_view_remote_guard` action `status`.
            LiveViewRemoteChanged {
                state: crate::LiveViewRemoteState,
            },
            /// A change on a board this connection watches (`subscribe_board`, capability
            /// [crate::BOARD_WS_CAPABILITY]). Events arrive in `seq` order, each once, after the
            /// subscription's `afterSeq`; a `resync` update ends the subscription.
            BoardUpdate {
                board_id: crate::BoardId,
                update: crate::BoardUpdate,
                /// The board's machine when the watch was forwarded there (`subscribe_board` with
                /// `machine`); omitted for this host's own boards.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
            },
        }
    };
}
