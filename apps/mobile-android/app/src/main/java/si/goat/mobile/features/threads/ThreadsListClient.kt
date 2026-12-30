package si.goat.mobile.features.threads

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.ffi.RustFillGroupId
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.launched.LaunchedThreadsClient
import si.goat.mobile.features.threads.list.MainListFill
import si.goat.mobile.features.threads.list.LaunchPageSourceSnapshot

/**
 * Thread row status matching RN `ThreadListStatus`
 * (`packages/client-runtime/src/state/threadListPriority.ts:9-64`,
 * `features/threads/thread-list-v2-row-meta.tsx:23-66`).
 */
enum class ThreadListStatus {
    APPROVAL,
    INPUT,
    REQUEST,
    WORKING,
    WAITING,
    FAILED,
    LIMITED,
    READY,
}

/**
 * Linked PR presentation kind matching RN `ThreadPrPresentation`
 * (`state/thread-pr-presentation.ts:23-35`).
 */
enum class ThreadPrLinkKind {
    PULL_REQUEST,
    STACK,
}

/** RN thread-list-v2-items.tsx:985-1034 history state shown in slim rows. */
enum class ThreadHistoryArchive { ARCHIVED, DELETED }

/**
 * Per-thread lifecycle and row metadata projected across the [ThreadsListClient] seam
 * (RN `EnvironmentThreadShell` fields read by `features/threads/threadListV2.ts`,
 * `threadListV2ListItems.ts`, `threadListV2LaunchFold.ts`, `thread-list-v2-items.tsx`).
 */
data class ThreadListItemMetadata(
    val threadId: String,
    val environmentId: String,
    val status: ThreadListStatus = ThreadListStatus.READY,
    val isSettled: Boolean = false,
    /** The group that the thread's computer counts it in, as in a group_rollups frame. */
    val groupKey: String = "",
    val isWorkingShelfCandidate: Boolean = false,
    val snoozedUntilEpochMs: Long? = null,
    val snoozedUntilLabel: String? = null,
    val wokeAtEpochMs: Long? = null,
    val lastVisitedAtEpochMs: Long? = null,
    val hasUnseenCompletion: Boolean = false,
    val canOperate: Boolean = true,
    val providerId: String? = null,
    val providerHistory: List<String> = emptyList(),
    val projectId: String = "",
    val projectWorkspaceRoot: String? = null,
    val originLabel: String? = null,
    val historyArchive: ThreadHistoryArchive? = null,
    val worktreePath: String? = null,
    /** The thread works in a worktree, also in one whose path the card does not name yet. */
    val worksInWorktree: Boolean = false,
    /** The host has a run, a queued one or an open question for the thread, so it refuses to move it. The row does not always say so. */
    val isBusyOnHost: Boolean = false,
    val lastError: String? = null,
    val launchedByThreadId: String? = null,
    val launchedByEnvironmentId: String? = null,
    /** The thread that the person put this one under. */
    val organizedParentThreadId: String? = null,
    val launchUnsentCount: Int = 0,
    val hasQueuedMessages: Boolean = false,
    val prKind: ThreadPrLinkKind = ThreadPrLinkKind.PULL_REQUEST,
    val prOthersCount: Int = 0,
    val prStackLayers: Int = 1,
    val prRepository: String = "",
    val prUrl: String? = null,
    val settledEpochMs: Long? = null,
    val activeOrderKey: String? = null,
    val isSubagent: Boolean = false,
    val isCodingBotWork: Boolean = false,
    val isBotSession: Boolean = false,
    val botWorkKind: String? = null,
    val launchedByKind: String? = null,
    val launchedByVia: String? = null,
    val launchedByWorkKind: String? = null,
    val rawLaunchedByThreadId: String? = null,
    val rawLaunchedByEnvironmentId: String? = null,
    val sideChatOfThreadId: String? = null,
    val hasActiveRun: Boolean = false,
    val isSideChat: Boolean = false,
    val isHiddenBotObservation: Boolean = false,
    val workingDurationLabel: String? = null,
    val isRemoteMachine: Boolean = false,
    val remoteMachineName: String? = null,
    val operateScopePending: Boolean = false,
    val settlementSupported: Boolean = true,
    val snoozeSupported: Boolean = true,
    val canSnooze: Boolean = true,
    val pinningSupported: Boolean = true,
    val pinReorderSupported: Boolean = true,
    val activeReorderSupported: Boolean = true,
    val autoSettleOptOutSupported: Boolean = true,
    val autoSettleDisabled: Boolean = false,
    val remoteThreadCommandsSupported: Boolean = false,
    val titleRegenerationSupported: Boolean = false,
    val isRegeneratingTitle: Boolean = false,
    val canMarkUnread: Boolean = false,
    val canTurnIntoProject: Boolean = false,
    val canArchive: Boolean = true,
    val branchName: String? = null,
    val canFork: Boolean = false,
    val canForkIntoWorktree: Boolean = false,
    val forkDisabledReason: String? = null,
    val pinOrderKey: String? = null,
    val softDeleteReceipts: Boolean? = true,
    val lastPromptEpochMs: Long? = null,
    val createdAtEpochMs: Long? = null,
    val unsettledEpochMs: Long? = null,
    val hasParsedPromptTimestamp: Boolean = false,
    val launchedByDetached: Boolean = false,
    val isRemoteDelegatedChild: Boolean = false,
    val directParentThreadId: String? = null,
    val lineageRelationship: String? = null,
    /** Where the card that is shown ends. Zero when it did not say. A read covers news up to here. */
    val cardSequence: Long = 0L,
    val isWorkerKind: Boolean = false,
    val forkedFromThreadId: String? = null,
    val place: ThreadPlace? = null,
)

/** Where a thread works, by its card. It decides the project or folder it is listed under. */
data class ThreadPlace(
    val workspaceRoot: String?,
    val cwd: String,
    /** The card says whether this is a git checkout. [mainRoot] is null when it is none. */
    val hasCheckout: Boolean,
    val mainRoot: String?,
    val repositoryKey: String?,
    val rootCommitSha: String?,
    val latestUserMessageMs: Long?,
)

/**
 * Unsent / draft task rendered above active rows
 * (RN `PendingNewTask`, `features/threads/threadListV2ListItems.ts:34-40`,
 * `features/threads/thread-list-v2-items.tsx:128-356`).
 */
data class PendingThreadDraft(
    val key: String,
    val title: String,
    val environmentId: String,
    val environmentLabel: String? = null,
    val projectKey: String? = null,
    val projectName: String = "",
    val isDraft: Boolean = true,
    val uploadFailed: Boolean = false,
)

/**
 * Cursor/budget request for index-backed thread listing and search
 * (RN `features/threads/usePagedThreadList.ts:78-261`, `state/rustShellQueries.ts:622-757`).
 */
data class ThreadsIndexPageRequest(
    val environmentId: String? = null,
    val projectKey: String? = null,
    val searchQuery: String = "",
    val limit: Int = 20,
    val includeSettled: Boolean = false,
)

/**
 * Index-backed page response from the host/local card index
 * (RN `RustThreadListQueryPage`, `state/rustShellQueries.ts:564-757`).
 */
data class ThreadsIndexPageResult(
    val threads: List<ThreadSummary>,
    val metadataByThreadId: Map<String, ThreadListItemMetadata> = emptyMap(),
    val hasMore: Boolean = false,
    val hiddenCount: Int = 0,
    val messageMatches: List<ThreadMessageSearchMatch> = emptyList(),
)

/**
 * O(machines) shell summary counts from Rust `shell_summary` for R5-08
 * (RN `features/fleet/useFleetMachines.ts:316-341`, `state/rustShellQueries.ts:199-266`).
 */
data class ThreadsShellMachineCounts(
    val machineId: String,
    val totalCards: Int = 0,
    val archivedCards: Int = 0,
    val runningCards: Int = 0,
    val needsYouCards: Int = 0,
)

/**
 * Data and action seam for Threads List V2 (PART B1): index paging, message search,
 * Priority read actions, and shell summary counts.
 *
 * Implemented by [PreviewGoatCoreClient] with deterministic fixtures; intentionally NOT
 * implemented by [UnboundGoatCoreClient] so controls backed by missing host RPCs stay hidden
 * (RN `thread-list-v2-priority-header.tsx`, `usePagedThreadList.ts`, `useThreadListV2.ts`).
 */
interface ThreadsListClient {
    val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>>

    val pendingThreadDrafts: StateFlow<List<PendingThreadDraft>>

    /** Groups of launched threads and external jobs. Null until a client that has them is ready. */
    val launchedThreads: StateFlow<LaunchedThreadsClient?> get() = NoLaunchedThreads

    /** Moves when a computer sends its projects. */
    val projectsVersion: StateFlow<Long> get() = NoProjects

    /** How much of the main list is on this phone. */
    val mainListFill: StateFlow<MainListFill> get() = NoFill

    /** Asks for the next threads of these groups, or of the group with the newest ones when [groups] is empty. */
    fun fillMore(groups: List<RustFillGroupId> = emptyList()) = Unit

    /** Asks again for every page that did not come. */
    fun retryFill() = Unit

    /** Live `launch_pages/1` & `launch_pages/2` snapshots from `card_page` frames, if available. */
    fun currentLaunchPageSources(): List<LaunchPageSourceSnapshot> = emptyList()

    /** RN `useRustShellThreadListQuery` + `projectCardPagerFor(id).next` (`usePagedThreadList.ts:227-238`). */
    suspend fun loadThreadsIndexPage(request: ThreadsIndexPageRequest): CoreValueResult<ThreadsIndexPageResult>

    /**
     * RN `threadEnvironment.visit` (`thread-list-v2-priority-header.tsx:40,66-69`). When only some threads fail, the
     * answer is [CoreActionResult.Rejected] with their ids.
     */
    suspend fun markThreadsRead(threadIds: List<String>, visitedAtEpochMs: Long): CoreActionResult

    /** RN `threadEnvironment.visit` for Woke acknowledgement (`thread-list-v2-items.tsx:1106-1115`). */
    suspend fun acknowledgeThreadWoke(threadId: String, visitedAtEpochMs: Long): CoreActionResult

    /** RN `summarizeRustShellMachines` / `shell_summary` (`useFleetMachines.ts:316-341`, `rustShellQueries.ts:229-234`). */
    suspend fun loadShellSummaryCounts(): CoreValueResult<Map<String, ThreadsShellMachineCounts>>
}

private val NoFill: StateFlow<MainListFill> = MutableStateFlow(MainListFill())
private val NoProjects: StateFlow<Long> = MutableStateFlow(0L)
private val NoLaunchedThreads: StateFlow<LaunchedThreadsClient?> = MutableStateFlow(null)
