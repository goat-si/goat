//! `ClientFrame` variants, part 4 of 10: card and thread subscriptions, VCS reads, terminals, refs and git actions. Each part appends its variants and passes
//! them on; the last part calls `client_frame_enum!` in `subscribe.rs`, which declares the enum.

macro_rules! client_frame_threads_git {
    ($($variants:tt)*) => {
        client_frame_forge_search! {
            $($variants)*
            /// Start `subscribeCards`. No cursor means "from the start".
            SubscribeCards {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
                after: Option<CardCursor>,
                /// `true`: also send remote machines' cards (R-D; absent-only, null is invalid). Absent or `false`: local
                /// cards only, as before; such a subscription never sees a remote card or a machine-scoped reset, and
                /// `after.remotes` is ignored.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                include_remote: Option<bool>,
                /// Push budget opt-ins (capability [crate::PUSH_CAPABILITY]; [crate::CardsOptions]). Absent-only
                /// (null is invalid); a host without the capability ignores it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::CardsOptions")]
                options: Option<crate::CardsOptions>,
                /// Opt into project paging without a cursor or known cards. Older hosts ignore
                /// this field and send a complete snapshot without a `card_page` acknowledgement.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::ProjectCardRequest")]
                project_page: Option<crate::ProjectCardRequest>,
            },
            /// This connection's push policy (capability [crate::PUSH_CAPABILITY]): `coalesceMs` 0 (off,
            /// the default) or [crate::PUSH_COALESCE_MIN_MS]..=[crate::PUSH_COALESCE_MAX_MS]. While on, every
            /// cards subscription of the connection holds a card frame for at most `coalesceMs` and sends
            /// only the newest version of each card (machine, thread), several of them as one `cards_changed`;
            /// any other frame of that subscription sends what it holds first, so frames keep their order
            /// across types (card frames of different cards may go out in either order). A card of a thread this
            /// connection has a `subscribe_thread` for is never held: it goes out at once, possibly before
            /// other cards' held versions.
            /// The fleet, fleet summary, host status and usage feeds send at most one frame per `coalesceMs`,
            /// the latest (a fleet delta then covers every change since the previous one). No `command_result`; a bad value or a host without the capability answers `error`.
            SetPush {
                coalesce_ms: u32,
            },
            /// Start `subscribeThread`. No cursor means "from the latest checkpoint".
            SubscribeThread {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
                thread_id: ThreadId,
                /// Destination machine; omitted for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                after: Option<ThreadCursor>,
                /// `true`: request a compact mobile tail (default [crate::limits::COMPACT_REPLAY_MAX_TURNS]
                /// turns and [crate::limits::COMPACT_REPLAY_MAX_BYTES] raw bytes, including the latest
                /// turn; always admits at least one line so cursors never deadlock). Absent-only (null is
                /// invalid).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                compact_window: Option<bool>,
                /// Optional override for max turns on fresh replay (host clamps to safe bounds, 1..=50).
                /// Absent-only (null is invalid).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "u32")]
                max_turns: Option<u32>,
                /// Optional override for max raw bytes on fresh replay (host clamps to safe bounds,
                /// 4096..=REPLAY_MAX_BYTES). Absent-only (null is invalid).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "u32")]
                max_bytes: Option<u32>,
                /// `true`: host may chunk replay `LogLine`s into `thread_event_batch` frames (up to
                /// [crate::limits::REPLAY_BATCH_MAX_EVENTS] lines and
                /// [crate::limits::REPLAY_BATCH_MAX_BYTES] bytes per frame, always at least one line)
                /// instead of individual `thread_event` frames. Absent or `false` keeps individual
                /// `thread_event` frames. Absent-only (null is invalid).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                accept_batches: Option<bool>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                include_inherited: Option<bool>,
                /// `true`: a fresh or reset replay folds settled turns other than the latest: each such
                /// turn's reasoning, tool calls, tool output and commentary lines stay out of the replay
                /// and `thread_caught_up.foldedTurns` says which range each turn omitted
                /// ([crate::FoldedTurnDigest]; `read_page` expands it). Absent or `false`: every line, as
                /// before. A host older than this ignores it and sends every line with no digests, so a
                /// client treats a missing `foldedTurns` as "nothing folded". Absent-only (null is invalid).
                /// A cursor resume never folds and never resends folded lines: a client that keeps replayed
                /// lines across restarts keeps the digests with them, or drops those lines and subscribes
                /// again without a cursor.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                fold_settled_turns: Option<bool>,
                /// `true`: an over-budget cursor resume delivers the latest window immediately with
                /// `thread_caught_up.replayGap` instead of `thread_reset(too_far_behind)`. Absent or
                /// `false` preserves legacy reset semantics; older hosts ignore it. Absent-only.
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                allow_replay_gap: Option<bool>,
            },
            Unsubscribe {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
            },
            /// Older lines for scroll-back: up to `limit` lines with `seq < before`.
            /// A page also stops before [crate::limits::REPLAY_MAX_BYTES] of encoded lines (v1
            /// threadHistoryPaging.ts:16-21 @ 916b5ccc1b2), except that its first line always goes, so a
            /// page is at most that budget plus one line. Item text above the blob threshold is kept in a
            /// blob, so a line near [crate::limits::HOST_FRAME_MAX_BYTES] is not expected. If a page's first
            /// line would still put the page over the cap, the request gets an `error` frame with its
            /// `reqId` and code `payload_too_large` (C5-28 rule 3). Known limit: scroll-back cannot pass that
            /// line; nothing is cut or skipped silently.
            ReadPage {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                thread_id: ThreadId,
                /// Destination machine; omitted for this host.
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
                before: u64,
                limit: u32,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                include_inherited: Option<bool>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "InheritedHistoryCursor")]
                inherited_cursor: Option<InheritedHistoryCursor>,
            },
            /// Host-side single-thread find (`Cmd+F`): scans the thread's persisted log (and
            /// optionally inherited fork ancestry) on the owning machine and returns compact
            /// match coordinates without streaming older JSONL pages over WebSocket.
            FindInThread {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                thread_id: ThreadId,
                /// Destination machine; omitted for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                #[schemars(length(min = 1, max = 200))]
                query: String,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                include_inherited: Option<bool>,
            },
            /// The client's text offset did not match; resend this item's text from offset 0.
            ResyncItem {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
                item_id: ItemId,
            },
            /// List local commits issued for a thread, optionally scoped to a turn.
            #[serde(deserialize_with = "closed_vcs_commits")]
            #[schemars(extend("additionalProperties" = false))]
            VcsCommits {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                thread_id: ThreadId,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "RunId")]
                run_id: Option<RunId>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// A thread's changed files for one Changes tab scope, without patches (lane P3-D). Answer:
            /// `vcs_diff` with the same `reqId`, or `error` naming it. `runId` picks a turn for the `turn`
            /// scope (the latest when absent). `ignoreWhitespace` defaults to true (v1 `getTurnDiff`).
            VcsDiff {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                thread_id: ThreadId,
                scope: crate::vcs::DiffScope,
                /// Full raw object ID for the commit scope; the host also checks issued membership.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "optional_commit_sha"
                )]
                #[ts(optional)]
                #[schemars(
                    with = "String",
                    regex(pattern = "^([0-9a-fA-F]{40}|[0-9a-fA-F]{64})$")
                )]
                commit_sha: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                run_id: Option<RunId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                ignore_whitespace: Option<bool>,
                /// `branch` scope: the base to compare with (a branch name such as `main` or
                /// `origin/main`, or a full `refs/heads/` / `refs/remotes/` ref; v1 `baseRef`). Absent:
                /// the host picks it as v1 does (configured base, upstream, remote default, main/master).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::GitRefName")]
                base_ref: Option<crate::GitRefName>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// The patch of some files between two commits a `vcs_diff` answer named (`from`, `to`);
            /// `paths` are repository-relative, a renamed file lists its old and new path. Answer:
            /// `vcs_patch` with the same `reqId`, or `error` naming it.
            VcsPatch {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                thread_id: ThreadId,
                from: String,
                to: String,
                #[schemars(length(max = 2000))]
                paths: Vec<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                ignore_whitespace: Option<bool>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Full old and new file contents between two commits a `vcs_diff` answer named (`from`, `to`)
            /// so DiffPanel can expand unchanged context lines (v1 `review.getDiffFileContents`,
            /// `packages/contracts/src/review.ts:79-94` @ 064e2b2814d). Answer: `vcs_diff_file_contents`
            /// with the same `reqId`, or `error` naming it.
            #[serde(deserialize_with = "closed_vcs_diff_file_contents")]
            #[schemars(extend("additionalProperties" = false))]
            VcsDiffFileContents {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                thread_id: ThreadId,
                #[schemars(length(min = 1, max = 128))]
                from: String,
                #[schemars(length(min = 1, max = 128))]
                to: String,
                #[schemars(length(min = 1, max = 4096))]
                old_path: String,
                #[schemars(length(min = 1, max = 4096))]
                new_path: String,
                change_type: crate::vcs::DiffFileChangeType,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Plan or apply restoring a thread's files to a checkpoint (part 2-02 §3.1). Answer:
            /// `checkpoint_restore` with the same `reqId` (a [crate::CheckpointRestoreAnswer]), or
            /// `error` naming it. `checkpointId` is `turn:<n>`. `dryRun: true` writes nothing and
            /// answers the plan; `dryRun: false` needs `expectedPlanHash` and applies a fresh plan,
            /// refused `stalePlan` when its hash differs. File restore needs the thread's own isolated
            /// worktree (host status `checkpointRestorePlan`).
            #[serde(deserialize_with = "closed_checkpoint_restore")]
            #[schemars(extend("additionalProperties" = false))]
            CheckpointRestore {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                thread_id: ThreadId,
                #[schemars(regex(pattern = "^turn:(0|[1-9][0-9]{0,8})$"))]
                checkpoint_id: String,
                dry_run: bool,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", regex(pattern = "^[0-9a-f]{64}$"))]
                expected_plan_hash: Option<String>,
                /// The thread's other machine (needs host status `remoteConversationBranching`).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Bring back the files a `checkpoint_restore` replaced (part 2-02 §3.2): `redoId` is the
            /// id that restore (or the previous redo) answered. Answer: `checkpoint_redo` with the same
            /// `reqId` (a [crate::CheckpointRestoreAnswer] with a new `redoId`), or `error`.
            #[serde(deserialize_with = "closed_checkpoint_redo")]
            #[schemars(extend("additionalProperties" = false))]
            CheckpointRedo {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                thread_id: ThreadId,
                #[schemars(regex(pattern = "^([0-9a-f]{40}|[0-9a-f]{64})$"))]
                redo_id: String,
                /// The thread's other machine (needs host status `remoteConversationBranching`).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Start a terminal for a thread (lane P3-T). `cwd` defaults to the thread's folder, `shell`
            /// (program and arguments) to the machine's shell. Answer: `command_result` with `terminal`.
            TerminalOpen {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                cwd: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                shell: Option<Vec<String>>,
                cols: u16,
                rows: u16,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Hand an idle thread's engine session to its interactive CLI in a terminal.
            /// Answer: `command_result` with `terminal`.
            TerminalOpenTui {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                cols: u16,
                rows: u16,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// A thread's terminals, live and ended. Answer: `command_result` with `terminals`. Reading and
            /// `terminal_close` are idempotent by nature; the open commands dedupe their `clientRequestId`.
            TerminalList {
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
            },
            /// End a terminal this GOAT owns.
            TerminalClose {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                terminal_id: String,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Clear a terminal this GOAT owns (v1 `terminal.clear`): its buffered output is dropped and every
            /// view starts again from empty (`terminal_output` with `reset`); nothing is sent to the program.
            /// Answer: `command_result` with `accepted`. Idempotent like `terminal_close`.
            TerminalClear {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                terminal_id: String,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Restart a terminal this GOAT owns (v1 `terminal.restart`): its program ends and starts again in
            /// the same folder with the same arguments at `cols`x`rows`, with empty history. herdr-core never
            /// reuses a terminal id, so the restarted terminal has a new `terminalId`; views of the old one get
            /// `terminal_exited` `killed`. Answer: `command_result` with `terminal`. Deduped by
            /// `clientRequestId` like `terminal_open`. A session's terminal hand-off is refused.
            TerminalRestart {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                terminal_id: String,
                cols: u16,
                rows: u16,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// List a folder's Git branches and remote-tracking refs (v1 `vcs.listRefs`; the fields after
            /// the ids are v1 `VcsListRefsInput`, git.ts:146-157 @ 916b5ccc1b2). Answer: `command_result`
            /// with `listRefs`. A folder outside any Git repository, or one that does not exist, answers
            /// `isRepo: false` with no refs. A read: every frame is answered afresh, never replayed.
            #[serde(deserialize_with = "closed_list_refs")]
            #[schemars(extend("additionalProperties" = false))]
            ListRefs {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                /// Case-insensitive substring of the ref name (v1 `filterBranchesForListQuery`).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::VcsListRefsQuery")]
                query: Option<crate::VcsListRefsQuery>,
                /// Index of the first ref to return: a previous answer's `nextCursor`.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "u32")]
                cursor: Option<u32>,
                /// Keep `origin/x` next to a local `x` (v1 drops it by default).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                include_matching_remote_refs: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::VcsRefKind")]
                ref_kind: Option<crate::VcsRefKind>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                refresh: Option<bool>,
                /// 1..=200 (v1 `GIT_LIST_BRANCHES_MAX_LIMIT`); 100 when absent.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "u32", range(min = 1, max = 200))]
                limit: Option<u32>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                /// Target peer machine; omit (or name this machine) to list refs locally.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Read a folder's local Git status and optional linked PR summary (P3-G; v1 `vcs.status`,
            /// `packages/contracts/src/git.ts:109-112,216-265` @ 916b5ccc1b2). Answer: `command_result`
            /// with `gitStatus`. A read outside the command lock: key reserved with its arguments, every
            /// identical repeat reads afresh.
            #[serde(deserialize_with = "closed_git_status")]
            #[schemars(extend("additionalProperties" = false))]
            GitStatus {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                /// When true, also consult the linked/open PR for the current branch (default false: zero
                /// forge I/O on passive status reads).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                include_pr: Option<bool>,
                /// When true, compute branch-vs-base diff totals (`branchChanges`) in addition to
                /// working-tree totals (default false).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                include_branch_changes: Option<bool>,
                /// When true, run an isolated non-interactive upstream fetch before reading local status
                /// so `behindCount` reflects recent remote pushes (default false).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                refresh_upstream: Option<bool>,
                /// Request PR templates from this base branch; an empty string selects the default base.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", length(max = 256))]
                pr_templates_base: Option<String>,
                /// Resolve the template base in the verified fork parent repository.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                pr_templates_target_parent: Option<bool>,
                /// Explicitly read the primary GitHub remote's fork parent.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                include_repository_parent: Option<bool>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Fast-forward the current branch from its upstream.
            #[serde(deserialize_with = "closed_git_pull")]
            #[schemars(extend("additionalProperties" = false))]
            GitPull {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::GitCwdOnlyIntent")]
                cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Run a local Git commit / push / create-PR stacked action (P3-G; v1 `git.runStackedAction`,
            /// `packages/contracts/src/git.ts:126-136,314-341` @ 916b5ccc1b2). Answer: `command_result`
            /// with `gitAction`. Deduped by `clientRequestId`, serialized per repository outside the
            /// global command lock.
            #[serde(deserialize_with = "closed_git_run_action")]
            #[schemars(extend("additionalProperties" = false))]
            GitRunAction {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                action: crate::GitStackedAction,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 10000))]
                commit_message: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                feature_branch: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 256))]
                branch_name: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "Vec<String>", length(min = 1, max = 4096))]
                file_paths: Option<Vec<String>>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 512))]
                pr_title: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", length(max = 65536))]
                pr_body: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 256))]
                pr_base_branch: Option<String>,
                /// Committed GitHub template path selected from the PR base tree.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(
                    with = "String",
                    length(min = 1, max = 4096),
                    regex(pattern = r"^(?!.*(?:^|/)\.{1,2}(?:/|$))[^/\\:\x00]+(?:/[^/\\:\x00]+)*$")
                )]
                pr_template_path: Option<String>,
                /// Create in the verified fork parent rather than the primary remote.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                pr_target_parent: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                pr_draft: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::GitCwdOnlyIntent")]
                cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Create a local Git branch from an optional start point (default `HEAD`), optionally checking
            /// it out (default `true`; v1 `vcs.createRef`, `packages/contracts/src/git.ts:189-199`).
            /// Answer: `command_result` with `gitCreateBranch`. Deduped by `clientRequestId`, serialized
            /// per repository outside the global command lock.
            #[serde(deserialize_with = "closed_git_create_branch")]
            #[schemars(extend("additionalProperties" = false))]
            GitCreateBranch {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                #[schemars(length(min = 1, max = 256))]
                branch: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 256))]
                start_point: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                checkout: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::GitCwdOnlyIntent")]
                cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Switch to an existing local Git branch or materialize & track a remote-tracking branch
            /// (v1 `vcs.switchRef`, `packages/contracts/src/git.ts:201-205,324-327`). Answer:
            /// `command_result` with `gitCheckoutBranch`. Deduped by `clientRequestId`, serialized per
            /// repository outside the global command lock.
            #[serde(deserialize_with = "closed_git_checkout_branch")]
            #[schemars(extend("additionalProperties" = false))]
            GitCheckoutBranch {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                #[schemars(length(min = 1, max = 256))]
                branch: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::GitCwdOnlyIntent")]
                cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Publish a local Git repository to a source control provider.
            #[serde(deserialize_with = "closed_publish_repository")]
            #[schemars(extend("additionalProperties" = false))]
            PublishRepository {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                #[schemars(length(min = 1, max = 32))]
                provider: String,
                #[schemars(length(min = 1, max = 256))]
                repository: String,
                #[schemars(length(min = 1, max = 100))]
                expected_account: String,
                visibility: crate::PublishVisibility,
                #[schemars(length(min = 1, max = 256))]
                remote_name: String,
                protocol: crate::PublishProtocol,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::GitCwdOnlyIntent")]
                cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Initialize Git in a workspace folder.
            #[serde(deserialize_with = "closed_git_init")]
            #[schemars(extend("additionalProperties" = false))]
            GitInit {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::GitCwdOnlyIntent")]
                cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Stage, unstage, revert or reapply one patch (the Changes panel's hunk actions) in the
            /// repository holding `cwd`: `git apply` (with `--cached` for the index, `--reverse` to
            /// undo), checked with `--check` first so a patch that no longer applies changes nothing.
            /// Paths are repository-relative. Answer: `command_result` with `gitApplyPatch`, or an error
            /// `patch_does_not_apply`, `not_repository` or `invalid_request`. Deduped by
            /// `clientRequestId`, serialized per repository outside the global command lock.
            #[serde(deserialize_with = "closed_git_apply_patch")]
            #[schemars(extend("additionalProperties" = false))]
            GitApplyPatch {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::GitCwdOnlyIntent")]
                cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
                #[schemars(length(min = 1, max = 1048576))]
                patch: String,
                action: crate::GitApplyPatchAction,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Delete a local Git branch (`-d` by default, `-D` when `force: true`), refusing current,
            /// default, and worktree-checked-out branches. Answer: `command_result` with
            /// `gitDeleteBranch`. Deduped by `clientRequestId`, serialized per repository outside the
            /// global command lock.
            #[serde(deserialize_with = "closed_git_delete_branch")]
            #[schemars(extend("additionalProperties" = false))]
            GitDeleteBranch {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                #[schemars(length(min = 1, max = 256))]
                branch: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                force: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::GitCwdOnlyIntent")]
                cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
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
