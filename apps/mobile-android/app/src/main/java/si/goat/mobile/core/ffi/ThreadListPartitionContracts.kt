package si.goat.mobile.core.ffi

/**
 * Kotlin side of thread_groups_ffi/partition_ffi.rs and bot_visibility_ffi.rs: which threads the list shows, in which section and order, what
 * is folded under what, and what Mark all as read reads. All rules are in Rust. DirectThreadListPartitionUniFfi implements this in
 * src/uniffiDirect. A build without the library has the one in src/uniffiStub, which cannot make a list and says so.
 */
interface ThreadListPartitionFfi {
    fun partition(input: RustListInput): RustListLayout

    /** The threads that get no row because of the bots: their own threads unless [showBotThreads], and always those of the bots fold. */
    fun threadIdsHiddenByBots(threads: List<RustListThread>, bots: List<RustListBot>, showBotThreads: Boolean, nowMs: Long): Set<String>

    /** The bots' coding threads that run now. */
    fun runningBotThreadIds(threads: List<RustListThread>, nowMs: Long): List<String>

    /** Who stays in the bots fold after [runningIds] are the ones that run: they, and for [holdMs] the ones that just ended. */
    fun noteBotsFold(current: List<RustBotsFoldHold>, runningIds: List<String>, nowMs: Long, holdMs: Long): List<RustBotsFoldHold>
}

enum class RustListStatus { APPROVAL, INPUT, REQUEST, WORKING, WAITING, FAILED, LIMITED, READY }

enum class RustListVariant { CARD, SLIM }

enum class RustListShelf { WORKING, SETTLED, SNOOZED }

enum class RustListSection { SNOOZED, PINNED, PRIORITY, ACTIVE, WORKING, SETTLED }

enum class RustOrganizedParent { UNSPECIFIED, DETACHED, PARENT }

/** Who started a thread. A null [environmentId] is the thread's own machine. */
data class RustListOrigin(val kind: String, val threadId: String, val environmentId: String?, val via: String?, val workKind: String?)

/** A thread by the words of its card. A null time was not on the card. */
data class RustListThread(
    val id: String, val machineId: String, val machineName: String, val title: String, val projectId: String, val projectName: String,
    val projectFilterKey: String?, val groupKey: String?, val lastMessagePreview: String,
    val isArchived: Boolean, val isPinned: Boolean, val pinOrderKey: String?, val activeOrderKey: String?,
    val sideChatOfThreadId: String?, val parentThreadId: String?, val lineageRelationship: String?,
    val organizedParent: RustOrganizedParent, val organizedParentThreadId: String?, val launchOrigin: RustListOrigin?,
    val isBotSession: Boolean, val botWorkKind: String?, val botId: String?, val isHiddenBotObservation: Boolean,
    val status: RustListStatus, val isWorking: Boolean, val hasQueuedSend: Boolean,
    val isUnread: Boolean, val isWoke: Boolean, val isKeptActive: Boolean, val isSettled: Boolean, val snoozedUntilMs: Long?,
    val canSettle: Boolean, val canOperate: Boolean,
    val childrenTotal: Int, val childrenRunning: Int, val childrenNeedsYou: Int, val hostGroupCounts: RustGroupCounts?,
    /** The thread stands behind the row of its external job. */
    val isBehindJob: Boolean,
    val createdMs: Long?, val updatedMs: Long?, val cardUpdatedMs: Long?, val lastPromptMs: Long?, val unsettledMs: Long?, val activeRunStartedMs: Long?,
    val workspaceRoot: String?, val cwd: String, val worktreePath: String?, val hasCheckout: Boolean, val mainRoot: String?,
    val repositoryKey: String?, val rootCommitSha: String?, val latestUserMessageMs: Long?,
    val hasMessageMatch: Boolean,
)

data class RustListBot(val id: String, val name: String, val machineId: String, val activeThreadId: String?, val isMain: Boolean)

/** The threads of a coordinator that its computer holds back. */
data class RustListLaunchPage(val parentId: String, val unsent: Int, val hostTotal: Int?, val isCrossMachine: Boolean)

data class RustListFillGroup(
    val id: RustFillGroupId, val machineId: String, val kind: RustMainGroupKind, val projectId: String?, val total: Long, val state: RustFillState, val isStale: Boolean,
)

data class RustListProjectFilterKey(val machineId: String, val projectId: String, val key: String)

data class RustListProjectView(
    /** The computer that counts as this machine does for the web: a folder on it needs no machine name. */
    val homeId: String?,
    val projects: List<RustSectionProject>, val machines: List<RustSectionMachine>, val closedKeys: Set<String>?, val limits: Map<String, Int>,
    val hasUnloadedPages: Boolean, val fillGroups: List<RustListFillGroup>, val fillMachines: Set<String>, val fillTopLevelMachines: Set<String>,
    val fillIsLoading: Boolean, val filterKeys: List<RustListProjectFilterKey>,
)

data class RustListInput(
    val threads: List<RustListThread>, val bots: List<RustListBot>, val nowMs: Long, val searchQuery: String, val machineId: String?, val projectKey: String?,
    val isDisjointScope: Boolean, val workingShelfEnabled: Boolean, val workingShelfExpanded: Boolean, val snoozedShelfExpanded: Boolean,
    val settledShelfExpanded: Boolean, val order: RustThreadOrder, val onScreenThreadIds: Set<String>, val keptJobRowIds: Set<String>,
    /** The settled state of each row that Priority showed last, by scope key. */
    val priorityHolds: Map<String, Boolean>, val priorityReleases: Set<String>,
    val showBotThreads: Boolean, val heldBotThreadIds: Set<String>, val botsFoldExpanded: Boolean, val pageLimit: Int, val pageOneLimit: Int?,
    val launchPages: List<RustListLaunchPage>, val projectView: RustListProjectView?, val showsJobs: Boolean,
)

data class RustListPaging(
    val hidden: Int, val remaining: Int, val isLoading: Boolean, val isFailed: Boolean, val canShowLess: Boolean, val offersMore: Boolean,
    val isAtLeast: Boolean, val canFill: Boolean,
)

sealed interface RustListItem {
    data object PinnedHeader : RustListItem
    data class BotsFoldHeader(val count: Int, val runningThreadIds: List<String>, val expanded: Boolean) : RustListItem

    /** [botId] is null when no known bot started the work. */
    data class BotsFoldRow(val threadId: String, val botId: String?, val botMachineId: String?, val botName: String) : RustListItem
    data object PriorityHeader : RustListItem
    data object ThreadsDivider : RustListItem
    data class Row(
        val threadId: String, val section: RustListSection, val variant: RustListVariant, val status: RustListStatus, val isSnoozed: Boolean,
        val isPinned: Boolean, val isSettled: Boolean, val isUnread: Boolean, val canMoveUp: Boolean, val canMoveDown: Boolean, val priorityRank: Int?,
    ) : RustListItem
    data class LaunchGroup(val coordinatorId: String, val counts: RustGroupCounts) : RustListItem
    data class ShelfHeader(val shelf: RustListShelf, val count: Int, val expanded: Boolean) : RustListItem
    data class ProjectHeader(
        val key: String, val label: String?, val note: String?, val count: Int, val isAtLeast: Boolean, val counts: RustGroupCounts, val expanded: Boolean,
        val groupIds: List<RustFillGroupId>,
    ) : RustListItem
    data class ProjectMore(val key: String, val paging: RustListPaging, val groupIds: List<RustFillGroupId>) : RustListItem
}

/** A coordinator whose computer reads its whole group with one call, and its own unread children. */
data class RustListReadGroup(val coordinatorId: String, val unseenChildIds: List<String>)

data class RustListReadPlan(
    val threadIds: List<String> = emptyList(), val groups: List<RustListReadGroup> = emptyList(), val releaseKeys: List<String> = emptyList(),
    val rowKeyByThreadId: Map<String, String> = emptyMap(),
)

data class RustListPriorityRoot(val threadId: String, val scopeKey: String, val isSettled: Boolean)

/** The threads that one listed coordinator started, also when it is folded itself. */
data class RustListLaunchGroup(val coordinatorId: String, val counts: RustGroupCounts, val childIds: List<String>)

data class RustListProjects(val closedKeys: Set<String>, val showsFailure: Boolean, val hasMoreOutside: Boolean)

data class RustListLayout(
    val items: List<RustListItem>,
    /** Every row of Priority, also behind Show more. Null while the list shows no Priority, when the holds stay as they are. */
    val everyPriority: List<RustListPriorityRoot>?,
    val settledCount: Int, val hiddenSettledCount: Int, val hiddenIdleCount: Int,
    val groups: List<RustListLaunchGroup>,
    val markAllRead: RustListReadPlan, val clearRead: RustListReadPlan, val projects: RustListProjects?,
    /** The library failed inside. The list is empty for that reason and not because there are no threads. */
    val hasFailed: Boolean,
)

/** One thread of the bots fold. [untilMs] is null while it runs. */
data class RustBotsFoldHold(val threadId: String, val untilMs: Long?)
