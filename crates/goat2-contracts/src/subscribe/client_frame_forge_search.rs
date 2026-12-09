//! `ClientFrame` variants, part 5 of 10: forge providers, pull request reads, VCS subscriptions, thread search and terminal input. Each part appends its variants and passes
//! them on; the last part calls `client_frame_enum!` in `subscribe.rs`, which declares the enum.

macro_rules! client_frame_forge_search {
    ($($variants:tt)*) => {
        client_frame_workspace_turns! {
            $($variants)*
            /// Probe forge providers and authentication status on this host (P3-G; `forge.providers`).
            /// Answer: `command_result` with `forgeProviders`. Read outside the command lock.
            #[serde(deserialize_with = "closed_forge_providers")]
            #[schemars(extend("additionalProperties" = false))]
            ForgeProviders {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::ProjectText")]
                cwd: Option<crate::ProjectText>,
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
            /// GitHub App device sign-in on this host (forge lane L2): `status`, or `start` / `cancel` /
            /// `signOut` for one allowed `host`. Answer: `command_result` with `forgeGithubApp`. With `machine`
            /// (only when `host_status.remoteSourceControl`) it runs on that Pen-linked machine, which keeps
            /// the token; only the user code and verification URL GitHub shows a person come back. Refused
            /// on the phone router.
            #[serde(deserialize_with = "closed_forge_github_app")]
            #[schemars(extend("additionalProperties" = false))]
            ForgeGithubApp {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                action: crate::ForgeGithubAppAction,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 253))]
                host: Option<String>,
                /// Sign in on another Pen-linked machine (Settings > Source Control for that machine).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            #[serde(deserialize_with = "closed_pull_request_list")]
            #[schemars(extend("additionalProperties" = false))]
            PullRequestList {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 512))]
                host: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", length(max = 2048), regex(pattern = r"^[^/]+/[^/]+$"))]
                repository: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(
                    with = "String",
                    regex(pattern = r"^\s*(?:\S(?:[\s\S]{0,198}\S)?)?\s*$")
                )]
                query: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(
                    with = "String",
                    regex(pattern = "^[a-zA-Z0-9]+(?:-[a-zA-Z0-9]+)*$"),
                    length(min = 1, max = 39)
                )]
                author: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                draft: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(
                    with = "String",
                    regex(pattern = "^(approved|changes-requested|review-required|none)$")
                )]
                review: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", regex(pattern = "^(passing|failing|pending)$"))]
                checks: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "Vec<String>", length(min = 1, max = 10), extend("items" = {"type":"string", "minLength":1, "maxLength":100, "pattern":r#"^[^"\\\x00-\x1f\x7f-\x9f\u2028\u2029]+$"#}))]
                labels: Option<Vec<String>>,
                state: crate::PullRequestListState,
                involvement: crate::PullRequestInvolvement,
                #[schemars(range(min = 1, max = 50))]
                limit: u8,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::PullRequestListCursor")]
                cursor: Option<crate::PullRequestListCursor>,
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
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                refresh: Option<bool>,
            },
            /// Search pull requests across repositories on one forge host (GitHub search, lane L5).
            /// Answer: `command_result` with `pullRequestSearch`. Read outside the command lock.
            #[serde(deserialize_with = "closed_pr_search")]
            #[schemars(extend("additionalProperties" = false))]
            PullRequestSearch {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 512))]
                host: Option<String>,
                relation: crate::PullRequestSearchRelation,
                state: crate::PullRequestListState,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "Vec<String>", length(min = 1, max = 25))]
                repositories: Option<Vec<String>>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "Vec<String>", length(min = 1, max = 10))]
                organizations: Option<Vec<String>>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(
                    with = "String",
                    regex(pattern = r"^\s*(?:\S(?:[\s\S]{0,198}\S)?)?\s*$")
                )]
                query: Option<String>,
                #[schemars(range(min = 1, max = 50))]
                limit: u8,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::PullRequestSearchCursor")]
                cursor: Option<crate::PullRequestSearchCursor>,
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
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                refresh: Option<bool>,
            },
            /// Read one pull request summary or full detail + checks through the host forge service
            /// (P3-G). Answer: `command_result` with `pullRequest` (and `pullRequestDetail` when
            /// `includeDetail: true`). Read outside the command lock.
            #[serde(deserialize_with = "closed_pull_request_get")]
            #[schemars(extend("additionalProperties" = false))]
            PullRequestGet {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                pull_request: crate::PullRequestRef,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                include_detail: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                refresh: Option<bool>,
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
            /// Read one issue using the target host's admitted forge credential.
            #[serde(deserialize_with = "closed_issue_get")]
            #[schemars(extend("additionalProperties" = false))]
            IssueGet {
                #[serde(deserialize_with = "client_frame_id")] #[schemars(length(min = 1, max = 256))] req_id: String,
                #[serde(deserialize_with = "client_frame_id")] #[schemars(length(min = 1, max = 256))] client_request_id: String,
                cwd: crate::ProjectText,
                issue: crate::IssueRef,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)] #[schemars(with = "ThreadId")] thread_id: Option<ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)] #[schemars(with = "ClosedMachineRef")] machine: Option<crate::MachineRef>,
            },
            /// Read a thread's linked pull request summary (and optional detail), refreshing when asked
            /// (P3-G; PR chip in thread header). Answer: `command_result` with `threadPullRequest`.
            /// Read outside the command lock.
            #[serde(deserialize_with = "closed_thread_pull_request")]
            #[schemars(extend("additionalProperties" = false))]
            ThreadPullRequest {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                refresh: Option<bool>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Link a pull request to a thread without replacing sibling linked pull requests.
            /// Answer: `command_result` with `threadPullRequest`.
            #[serde(deserialize_with = "closed_link_thread_pull_request")]
            #[schemars(extend("additionalProperties" = false))]
            LinkThreadPullRequest {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                pull_request: crate::PullRequestRef,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 2048))]
                url: Option<String>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Unlink one pull request from a thread, preserving any other linked pull requests.
            /// Answer: `command_result` with `threadPullRequest`.
            #[serde(deserialize_with = "closed_unlink_thread_pull_request")]
            #[schemars(extend("additionalProperties" = false))]
            UnlinkThreadPullRequest {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                pull_request: crate::PullRequestRef,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Toggle explicit host watch on a pull request for a thread (v1 `thread.pull-request.watch`,
            /// `apps/server/src/pullRequest/PullRequestWatchService.ts:105-178` @ `064e2b2814d`).
            /// Answer: `command_result` with `threadPullRequest`.
            #[serde(deserialize_with = "closed_watch_thread_pull_request")]
            #[schemars(extend("additionalProperties" = false))]
            WatchThreadPullRequest {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                pull_request: crate::PullRequestRef,
                watching: bool,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 2048))]
                url: Option<String>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Subscribe to host-wide pull request refresh epochs (`HostFrame::PullRequestRefreshes`),
            /// emitted on subscribe and whenever PR links, watches, or forge caches invalidate.
            #[serde(deserialize_with = "closed_subscribe_pull_request_refreshes")]
            #[schemars(extend("additionalProperties" = false))]
            SubscribePullRequestRefreshes {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
            },
            /// Open a visibility lease on a pull request surface (P3-G): emits `pull_request_changed` on
            /// initial read, on push/PR-create invalidation, and on the v1 check/detail polling cadence
            /// while subscribed. Zero forge requests run once unsubscribed.
            #[serde(deserialize_with = "closed_subscribe_pull_request")]
            #[schemars(extend("additionalProperties" = false))]
            SubscribePullRequest {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
                cwd: crate::ProjectText,
                pull_request: crate::PullRequestRef,
                #[serde(default, skip_serializing_if = "Option::is_none")]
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
            /// Open a live VCS status subscription for a folder (v1 `vcs.status` / `VcsStatusBroadcaster`,
            /// `apps/server/src/vcs/VcsStatusBroadcaster.ts` @ 9a305e95e5b). Emits `vcs_status_changed` on
            /// initial read, on local `.git/` or worktree edits, and on periodic isolated upstream fetches
            /// when `automaticGitFetchInterval > 0`. Stops watching and fetching once unsubscribed.
            #[serde(deserialize_with = "closed_subscribe_vcs_status")]
            #[schemars(extend("additionalProperties" = false))]
            SubscribeVcsStatus {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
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
                /// When true, compute branch-vs-base diff totals (`branchChanges`) on each update
                /// (default false).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                include_branch_changes: Option<bool>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Open a lightweight live current-branch subscription for a folder (v1 `vcs.watchBranch` /
            /// `headWatchers.ts` @ 9a305e95e5b). Emits `vcs_branch_changed` on initial read and whenever
            /// HEAD switches branches, detaches, or enters/leaves a Git repository.
            #[serde(deserialize_with = "closed_subscribe_vcs_branch")]
            #[schemars(extend("additionalProperties" = false))]
            SubscribeVcsBranch {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
                cwd: crate::ProjectText,
                #[serde(default, skip_serializing_if = "Option::is_none")]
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
            /// Run an explicit non-interactive isolated upstream fetch for a folder, broadcast any fresh
            /// snapshot to active `subscribe_vcs_status` subscribers, and answer `command_result` with
            /// `gitStatus`. A read outside the command lock: key reserved with its arguments, every
            /// identical repeat refreshes afresh.
            #[serde(deserialize_with = "closed_vcs_refresh_upstream")]
            #[schemars(extend("additionalProperties" = false))]
            VcsRefreshUpstream {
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
                /// When true, also consult the linked/open PR for the current branch (default false).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                include_pr: Option<bool>,
                /// When true, compute branch-vs-base diff totals (`branchChanges`, default false).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                include_branch_changes: Option<bool>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Search thread titles and finished messages (P5-S; v1 `orchestration.searchThreads`,
            /// threadSearch.ts:15-53 @ 916b5ccc1b2). Answer: `command_result` with `searchThreads`,
            /// a read outside the command lock: its `clientRequestId` is reserved with its arguments
            /// (another command or other arguments under it: `idempotency_conflict`), an identical repeat
            /// searches again and nothing is replayed. The bounds are the frame's own (a bad frame
            /// otherwise): `query` trimmed to 2..=200 UTF-16 units (MCP `thread.search`'s `SearchQuery`),
            /// `limit` 1..=50, at most 200 `projectIds`, every option absent-only (null invalid). A host
            /// without a search index answers `not_available`; more than 2 running and 8 waiting searches on
            /// one connection answer `search_busy` (resource_exhausted, retryable).
            SearchThreads {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Trimmed, then 2..=200 UTF-16 units (the MCP `thread.search` query type).
                query: crate::SearchQuery,
                /// Only threads in these projects (v1 `projectIds`); absent searches every project.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::thread_search::search_project_ids"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<String>", length(max = 200))]
                project_ids: Option<Vec<crate::ProjectId>>,
                /// Archived threads too (default false).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                include_archived: Option<bool>,
                /// Titles only, no message search (v1 `titlesOnly`, for pickers).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                titles_only: Option<bool>,
                /// Only threads of these kinds; absent searches every kind (filters in SQL before `limit`).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::thread_search::search_kinds"
                )]
                #[ts(optional, as = "Option<Vec<ThreadKindKnown>>")]
                #[schemars(with = "Vec<ThreadKindKnown>", length(max = 10))]
                kinds: Option<Vec<ThreadKind>>,
                /// When `true`, exclude side-chat threads in SQL before `limit` (absent = include).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                exclude_side_chats: Option<bool>,
                /// Page size, 1..=50 (v1 `limit`); 50 when absent.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::thread_search::search_limit"
                )]
                #[ts(optional)]
                #[schemars(with = "u32", range(min = 1, max = 50))]
                limit: Option<u32>,
                /// Matches to skip: a previous answer's `nextOffset`.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "u32")]
                offset: Option<u32>,
                /// Retry only these remote peer host ids (skipping local and other peers); absent searches local + all connected peers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::thread_search::search_hosts"
                )]
                #[ts(optional)]
                #[schemars(
                    with = "Vec<crate::thread_search::SearchHostIdSchema>",
                    length(min = 1, max = 32)
                )]
                hosts: Option<Vec<String>>,
                /// Which threads to read (W4-1): `thread` and `subtree` need `threadId` and read this
                /// machine only; `project` needs `projectIds`; `all` takes none. Absent: `projectIds`
                /// decides, as before.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::ThreadSearchScope")]
                scope: Option<crate::ThreadSearchScope>,
                /// The thread a `thread` or `subtree` scope starts at.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                /// Only messages written at or after this time (RFC 3339 or `YYYY-MM-DD` UTC); titles
                /// are then not matched.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::thread_search::search_time"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 64), regex(pattern = r"\S"))]
                since: Option<String>,
                /// Only messages written before this time (a bare date covers that whole day).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::thread_search::search_time"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 64), regex(pattern = r"\S"))]
                until: Option<String>,
                /// Only messages by these roles; titles are then not matched.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::thread_search::search_roles"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<crate::ThreadSearchRole>", length(min = 1, max = 2))]
                roles: Option<Vec<crate::ThreadSearchRole>>,
                /// Up to this many hits of each thread, newest message first (1..=20; absent: one).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::thread_search::search_hits_per_thread"
                )]
                #[ts(optional)]
                #[schemars(with = "u32", range(min = 1, max = 20))]
                hits_per_thread: Option<u32>,
                /// Neighbouring messages returned on each side of a message hit (0..=3; absent: 0).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::thread_search::search_context"
                )]
                #[ts(optional)]
                #[schemars(with = "u32", range(min = 0, max = 3))]
                context_messages: Option<u32>,
            },
            /// Stream a terminal's output: the buffer from `after` (the start when absent or from another
            /// attach), then live `terminal_output`. `cols`/`rows` size the terminal if this is the first view.
            SubscribeTerminal {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
                terminal_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                after: Option<crate::terminal::TerminalCursor>,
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
                /// Ask for `terminal_resized` frames: the terminal's grid now, then each time it changes
                /// (another viewer or another client of the core resized it). A host that predates this
                /// field ignores it and never sends them.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                resize_notifications: Option<bool>,
            },
            /// Keys or pasted text, terminal-encoded. No `command_result` (keystrokes are high-rate); a
            /// failure comes back as an `error` frame naming the terminal.
            /// Non-empty, at most [crate::limits::TERMINAL_INPUT_MAX_UTF16] UTF-16 units; clients split
            /// longer pastes across frames.
            /// Contains secrets: never log or persist this frame (typed passwords reach the shell here).
            TerminalInput {
                terminal_id: String,
                data: String,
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
            /// The view's size in cells (cols 1..=1000, rows 1..=500). No `command_result`, as
            /// `terminal_input`.
            TerminalResize {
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
        }
    };
}
