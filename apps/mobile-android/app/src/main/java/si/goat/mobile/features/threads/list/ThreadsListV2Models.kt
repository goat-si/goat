package si.goat.mobile.features.threads.list

import si.goat.mobile.R
import si.goat.mobile.core.ffi.RustFillGroupId
import si.goat.mobile.core.ffi.RustGroupSummaryPart
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.core.models.PullRequestBadgeState
import si.goat.mobile.features.threads.ThreadChildKind
import si.goat.mobile.features.threads.ThreadHistoryArchive
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadPrLinkKind
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.launched.ExternalJobItem
import si.goat.mobile.features.threads.launched.PastJobs
import si.goat.mobile.features.threads.launched.ThreadReadPlan
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef

/** RN `THREAD_LIST_V2_SETTLED_INITIAL_COUNT` (`features/threads/threadListV2.ts:192`). */
const val THREAD_LIST_V2_SETTLED_INITIAL_COUNT = 10

/** RN `PROJECT_THREAD_PAGE_COUNT` (`features/threads/threadListV2.ts:195`). */
const val PROJECT_THREAD_PAGE_COUNT = 20

/** Row visual variant matching RN `ThreadListV2Item["variant"]` (`threadListV2Types.ts`). */
enum class ThreadListV2RowVariant {
    CARD,
    SLIM,
}

/** Shelf kind matching RN `ShelfKind` (`features/threads/thread-list-v2-shelf-header.tsx:13`). */
enum class ThreadListV2ShelfKind(val label: String) {
    WORKING("Working"),
    SNOOZED("Snoozed"),
    SETTLED("Settled"),
}

/** Dot state for folded launch children (`features/threads/thread-list-v2-group-rows.tsx:17-21`). */
enum class ThreadListV2LaunchChildState {
    WORKING,
    ATTENTION,
    FINISHED,
}

/** Highest urgency lifted from folded children onto a launcher row (`threadListV2LaunchFold.ts`). */
enum class ThreadListV2LaunchLift {
    APPROVAL,
    INPUT,
    WORKING,
    UNSEEN,
}

/** Fail-closed host reachability for a thread row so offline/unknown hosts never spin "Working". */
enum class ThreadMachineReachability {
    ONLINE,
    CONNECTING_OR_UNKNOWN,
    OFFLINE,
}

/**
 * Resolves [ThreadMachineReachability] fail-closed whenever a host catalog is present:
 * - Only hosts explicitly in [onlineHostIds] count as [ThreadMachineReachability.ONLINE].
 * - Empty host catalog on cold start maps to [ThreadMachineReachability.CONNECTING_OR_UNKNOWN] (no spinner/tick).
 * - Non-empty host catalog without an online match maps to [ThreadMachineReachability.OFFLINE].
 */
internal fun resolveThreadMachineReachability(
    environmentId: String,
    onlineHostIds: Set<String>,
    offlineHostIds: Set<String>,
    hasHostCatalog: Boolean,
): ThreadMachineReachability {
    val cleanEnv = environmentId.trim()
    val hasExplicitHosts = onlineHostIds.isNotEmpty() || offlineHostIds.isNotEmpty()
    if (!hasHostCatalog && !hasExplicitHosts) return ThreadMachineReachability.ONLINE
    if (cleanEnv.isNotEmpty() && cleanEnv in onlineHostIds) return ThreadMachineReachability.ONLINE
    if (cleanEnv.isNotEmpty() && cleanEnv in offlineHostIds) return ThreadMachineReachability.OFFLINE
    return if (hasExplicitHosts) ThreadMachineReachability.OFFLINE else ThreadMachineReachability.CONNECTING_OR_UNKNOWN
}

/** Tone bucket matching RN `STATUS_LABEL_BY_STATUS` (`thread-list-v2-row-meta.tsx:23-66`). */
enum class ThreadStatusTone {
    WARNING,
    FOCUS,
    MUTED,
    DANGER,
}

/**
 * Row trailing status presentation matching RN `STATUS_LABEL_BY_STATUS`
 * (`features/threads/thread-list-v2-row-meta.tsx:19-66`).
 *
 * Needs-you states (`Input`, `Request`) share `FOCUS`; `Approval`/`Limited` use `WARNING`;
 * `Failed` uses `DANGER`; running work (`Working`, `Waiting`) stays `MUTED`; `READY` shows no
 * status word at all (unread is conveyed by semibold title weight, INV-08).
 */
data class ThreadStatusWord(
    val status: ThreadListStatus,
    val labelRes: Int,
    val tone: ThreadStatusTone,
    val showsSpinner: Boolean = false,
)

/** Maps [ThreadListStatus] to its RN status word, or null for [ThreadListStatus.READY]. */
fun resolveThreadStatusWord(status: ThreadListStatus): ThreadStatusWord? = when (status) {
    ThreadListStatus.APPROVAL -> ThreadStatusWord(status, R.string.thread_row_approval, ThreadStatusTone.WARNING)
    ThreadListStatus.INPUT -> ThreadStatusWord(status, R.string.thread_row_input, ThreadStatusTone.FOCUS)
    ThreadListStatus.REQUEST -> ThreadStatusWord(status, R.string.thread_row_request, ThreadStatusTone.FOCUS)
    ThreadListStatus.WORKING -> ThreadStatusWord(status, R.string.thread_row_working, ThreadStatusTone.MUTED, showsSpinner = true)
    ThreadListStatus.WAITING -> ThreadStatusWord(status, R.string.thread_row_waiting, ThreadStatusTone.MUTED)
    ThreadListStatus.FAILED -> ThreadStatusWord(status, R.string.thread_row_failed, ThreadStatusTone.DANGER)
    ThreadListStatus.LIMITED -> ThreadStatusWord(status, R.string.thread_row_limited, ThreadStatusTone.WARNING)
    ThreadListStatus.READY -> null
}

/**
 * Interactive PR control model matching RN `ThreadPrPresentation` & `useOpenThreadPullRequests`
 * (`state/thread-pr-presentation.ts:64-137`, `features/threads/use-open-thread-pull-requests.ts:13-35`).
 *
 * UI composables must gate rendering on `navigator.canDraw(route)`.
 */
data class ThreadListV2PrControl(
    val label: String,
    val state: PullRequestBadgeState?,
    val isDraft: Boolean,
    val isStack: Boolean,
    val number: Int,
    val linkedCount: Int,
    val opensList: Boolean,
    val route: GoatRoute,
)

/**
 * Resolves the RN pull-request control and destination route for a thread row
 * (`state/thread-pr-presentation.ts:43-137`, `use-open-thread-pull-requests.ts:18-28`).
 */
fun resolveThreadPrControl(
    thread: ThreadSummary,
    metadata: ThreadListItemMetadata?,
): ThreadListV2PrControl? {
    val number = thread.pullRequestNumber ?: return null
    val state = thread.pullRequestState
    val isDraft = state == PullRequestBadgeState.DRAFT
    val isStack = metadata?.prKind == ThreadPrLinkKind.STACK && (metadata.prStackLayers) > 1
    val others = metadata?.prOthersCount ?: 0
    val opensList = isStack || others > 0
    val label = when {
        isStack -> metadata!!.prStackLayers.toString()
        others > 0 -> "+${others + 1}"
        else -> number.toString()
    }
    val envId = metadata?.environmentId?.ifBlank { thread.environmentId } ?: thread.environmentId
    val route: GoatRoute = if (opensList) {
        GoatRoute.ThreadPullRequests(GoatThreadRef(environmentId = envId, threadId = thread.id))
    } else {
        val projectId = metadata?.projectId?.takeIf { it.isNotBlank() } ?: return null
        val repository = metadata?.prRepository?.takeIf { it.isNotBlank() } ?: return null
        GoatRoute.PullRequest(
            environmentId = envId,
            projectId = projectId,
            repository = repository,
            number = number,
        )
    }
    return ThreadListV2PrControl(
        label = label,
        state = state,
        isDraft = isDraft,
        isStack = isStack,
        number = number,
        linkedCount = if (isStack) metadata!!.prStackLayers else others + 1,
        opensList = opensList,
        route = route,
    )
}

/**
 * Flat virtualized list entries matching RN `ThreadListV2ListItem`
 * (`features/threads/threadListV2ListItems.ts:20-108`).
 */
sealed interface ThreadListV2Entry {
    val key: String

    data class BotsFoldHeader(
        val count: Int,
        val runningThreadKeys: List<String>,
        val expanded: Boolean,
        override val key: String = "v2-bots-fold-header",
    ) : ThreadListV2Entry

    data class BotsFoldRow(
        val thread: ThreadSummary,
        val botName: String,
        val machineLabel: String?,
        /** The bot whose face the row shows; null when no known bot started the work, then it is GOAT's. */
        val bot: BotSummary? = null,
        override val key: String = "v2-bots-fold-row:${thread.environmentId}:${thread.id}",
    ) : ThreadListV2Entry

    /** The label over the pinned threads, which stand at the very top of the list (web Pinned section). */
    data class PinnedHeader(
        override val key: String = "v2-pinned-header",
    ) : ThreadListV2Entry

    data class PriorityHeader(
        val count: Int,
        val rowThreadIds: List<String>,
        val canMarkAllRead: Boolean,
        val canClearRead: Boolean,
        val hasPrioritySeam: Boolean,
        override val key: String = "v2-priority-header",
    ) : ThreadListV2Entry

    data class ThreadsDivider(
        override val key: String = "v2-threads-header",
    ) : ThreadListV2Entry

    data class PendingRow(
        val draft: PendingThreadDraft,
        val showPendingDivider: Boolean,
        val showTrailingDivider: Boolean,
        override val key: String = "v2-pending:${draft.key}",
    ) : ThreadListV2Entry

    data class ThreadRow(
        val thread: ThreadSummary,
        val variant: ThreadListV2RowVariant,
        val status: ThreadListStatus,
        val statusWord: ThreadStatusWord?,
        val workingDurationLabel: String?,
        val isUnread: Boolean,
        val isWoke: Boolean,
        val isPinned: Boolean,
        val isSnoozed: Boolean,
        val snoozeWakeLabel: String?,
        val timeLabel: String,
        val depth: Int,
        val providerId: String?,
        val providerHistory: List<String>,
        val folderAndOriginLabel: String,
        val hasProject: Boolean,
        val lastError: String?,
        val searchExcerpt: String?,
        val showWorktreeGlyph: Boolean,
        val prControl: ThreadListV2PrControl?,
        val machineLabel: String?,
        val hasQueuedMessages: Boolean,
        val showTrailingDivider: Boolean,
        val isSettled: Boolean = false,
        val canMoveUp: Boolean = false,
        val canMoveDown: Boolean = false,
        val historyArchive: ThreadHistoryArchive? = null,
        val childKind: ThreadChildKind? = null,
        /** Host reports auto-review active on this thread; silent (`false`) by default (`PHIL-02`). */
        val autoReviewActive: Boolean = false,
        /** The message a search listed this row for. The row opens its thread there. */
        val searchMessageId: String? = null,
        /** Fail-closed host reachability for gating spinners and live elapsed ticks. */
        val machineReachability: ThreadMachineReachability = ThreadMachineReachability.ONLINE,
        override val key: String = "v2-thread:${thread.environmentId}:${thread.id}",
    ) : ThreadListV2Entry {
        val isMachineOnline: Boolean
            get() = machineReachability == ThreadMachineReachability.ONLINE
    }

    /** The line under a coordinator. A tap opens the sheet of its threads. */
    data class LaunchGroupRow(
        val coordinatorId: String,
        val parentKey: String,
        val depth: Int,
        val parts: List<RustGroupSummaryPart>,
        override val key: String = "v2-launch-group:$parentKey",
    ) : ThreadListV2Entry

    /** An active job of an external client. A tap opens its sheet. */
    data class JobRow(
        val item: ExternalJobItem,
        val parts: List<RustGroupSummaryPart>,
        override val key: String = "v2-job:" + item.environmentId + ":" + item.job.jobId,
    ) : ThreadListV2Entry

    /** The last line of the list. A tap opens the jobs that ended. */
    data class PastJobsRow(
        val computers: List<PastJobs>,
        override val key: String = "v2-past-jobs",
    ) : ThreadListV2Entry {
        val count: Long get() = computers.sumOf { it.count }
    }

    data class ShelfHeader(
        val kind: ThreadListV2ShelfKind,
        val count: Int,
        val expanded: Boolean,
        val disabled: Boolean,
        /** Not every thread is on this phone yet, so there can be more than [count]. */
        val isAtLeast: Boolean = false,
        override val key: String = "v2-${kind.name.lowercase()}-shelf",
    ) : ThreadListV2Entry

    /** The name of a project in the project view. */
    data class ProjectHeader(
        val sectionKey: String,
        /** Null for the threads without a project. */
        val label: String?,
        val count: Int,
        val isAtLeast: Boolean,
        /** What waits, runs and has news in it. */
        val parts: List<RustGroupSummaryPart>,
        val expanded: Boolean,
        val disabled: Boolean,
        val groupIds: List<RustFillGroupId> = emptyList(),
        /** The machine or the path, when another section has the same label. */
        val note: String? = null,
        override val key: String = "v2-project:$sectionKey",
    ) : ThreadListV2Entry

    /** The last row of an open project that has more threads. */
    data class ProjectMoreRow(
        val sectionKey: String,
        val paging: ThreadListV2PagingState,
        val groupIds: List<RustFillGroupId>,
        override val key: String = "v2-project-more:$sectionKey",
    ) : ThreadListV2Entry
}

/**
 * Footer paging state matching RN `usePagedThreadList().paging` & `ThreadListV2ShowMoreRow`
 * (`features/threads/usePagedThreadList.ts:243-260`, `thread-list-v2-group-rows.tsx:117-150`).
 */
data class ThreadListV2PagingState(
    val hiddenCount: Int = 0,
    val isLoading: Boolean = false,
    val isFailed: Boolean = false,
    val canLoadMore: Boolean = false,
    val canShowLess: Boolean = false,
    val isSearchScope: Boolean = false,
    /** A computer holds more threads than [hiddenCount]. */
    val isAtLeast: Boolean = false,
    /** Some of them come only when the person asks. */
    val canFillMore: Boolean = false,
    /** All that are not on screen, also those only a computer counts. Null when [hiddenCount] is all that is known. */
    val notShownCount: Int? = null,
) {
    /** How many rows the next tap shows. */
    val step: Int get() = if (canFillMore) PROJECT_THREAD_PAGE_COUNT else minOf(hiddenCount, PROJECT_THREAD_PAGE_COUNT)

    /** What is left is named only when one tap does not show it all, as on web (sidebarPaging.tsx). */
    val left: Int? get() = (notShownCount ?: hiddenCount).takeIf { canLoadMore && !isLoading && !isFailed && !isSearchScope && it > PROJECT_THREAD_PAGE_COUNT }

    val isVisible: Boolean
        get() = canLoadMore || canShowLess
}

/** Priority header action plans (`threadListV2PriorityRead.ts:20-69`, `threadListPriority.ts:230-287`). */
data class PriorityReadPlan(
    /** The unread threads, and the coordinators whose computer counts unread threads this phone may not hold. */
    val reads: ThreadReadPlan = ThreadReadPlan(emptyMap()),
    val releaseKeys: List<String> = emptyList(),
    /** The Priority row each thread or coordinator above belongs to. A read that fails puts that row back. */
    val rowKeyByThreadId: Map<String, String> = emptyMap(),
) {
    val hasReads: Boolean get() = reads.threads.isNotEmpty() || reads.groups.isNotEmpty()
}

data class ThreadListV2PartitionResult(
    val entries: List<ThreadListV2Entry>,
    val visibleThreads: List<ThreadSummary>,
    val priorityRootKeys: Map<String, Boolean>,
    val priorityMarkAllPlan: PriorityReadPlan,
    val priorityClearReadPlan: PriorityReadPlan,
    val hiddenSettledCount: Int,
    val settledTotalCount: Int,
    val paging: ThreadListV2PagingState,
    val unsentDraftCount: Int = 0,
    /** How much of what the filters leave is on this phone. */
    val fill: MainListScope = MainListScope(),
    /** Every coordinator of the list with the threads it started, also those inside another group. */
    val groups: Map<String, LaunchedGroup> = emptyMap(),
    /** The projects that are closed in the project view. Null in the other view. */
    val closedProjects: Set<String>? = null,
)
