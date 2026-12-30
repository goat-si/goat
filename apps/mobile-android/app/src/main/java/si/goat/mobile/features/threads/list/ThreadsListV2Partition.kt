package si.goat.mobile.features.threads.list

import si.goat.mobile.core.ffi.DirectThreadGroupsUniFfi
import si.goat.mobile.core.ffi.DirectThreadListPartitionUniFfi
import si.goat.mobile.core.ffi.RustGroupSummaryPart
import si.goat.mobile.core.ffi.RustListItem
import si.goat.mobile.core.ffi.RustListLayout
import si.goat.mobile.core.ffi.RustListPaging
import si.goat.mobile.core.ffi.RustListReadPlan
import si.goat.mobile.core.ffi.RustListSection
import si.goat.mobile.core.ffi.RustListShelf
import si.goat.mobile.core.ffi.RustListVariant
import si.goat.mobile.core.ffi.RustThreadOrder
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadProjectLabel
import si.goat.mobile.features.threads.launched.GroupRead
import si.goat.mobile.features.threads.launched.ThreadReadPlan
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.models.ThreadSummary

/** What the Threads list is made from: the threads, the filters, and how the person left the shelves. */
data class ThreadListV2Input(
    val threads: List<ThreadSummary>,
    val metadataByThreadId: Map<String, ThreadListItemMetadata> = emptyMap(),
    val pendingDrafts: List<PendingThreadDraft> = emptyList(),
    val selectedMachineId: String? = null,
    val selectedProjectKey: String? = null,
    val projectGrouping: ThreadProjectGrouping = ThreadProjectGrouping.Default,
    val hostLabelsById: Map<String, String> = emptyMap(),
    val hostCount: Int = hostLabelsById.size,
    val onlineHostIds: Set<String> = emptySet(),
    val offlineHostIds: Set<String> = emptySet(),
    val hasHostCatalog: Boolean = false,
    val searchQuery: String = "",
    val messageMatchesByThreadId: Map<String, ThreadMessageSearchMatch> = emptyMap(),
    val nowEpochMs: Long = Long.MAX_VALUE / 2,
    val shelfPreferencesLoaded: Boolean = true,
    val workingShelfEnabled: Boolean = true,
    val showGoatBotThreads: Boolean = false,
    val workingShelfExpanded: Boolean = false,
    val snoozedShelfExpanded: Boolean = false,
    val settledShelfExpanded: Boolean = false,
    val settledLimit: Int = THREAD_LIST_V2_SETTLED_INITIAL_COUNT,
    val launched: LaunchedSlice = LaunchedSlice(),
    val priorityHolds: Map<String, Boolean> = emptyMap(),
    val priorityReleases: Set<String> = emptySet(),
    val hasPrioritySeam: Boolean = false,
    val unloadedMoreCount: Int = 0,
    val hasUnloadedMorePages: Boolean = false,
    val isLoadingMore: Boolean = false,
    val isLoadMoreFailed: Boolean = false,
    val isSearchPending: Boolean = false,
    val isSearchFailed: Boolean = false,
    val searchHasMore: Boolean = false,
    val searchHiddenCount: Int = 0,
    val isDisjointScope: Boolean = false,
    val pageOneLimit: Int? = null,
    val bots: List<si.goat.mobile.core.models.BotSummary> = emptyList(),
    val botsFoldExpanded: Boolean = false,
    /** Bot threads whose run ended a moment ago and that the bots fold still counts ([ThreadsBotsFoldHold]). */
    val heldBotThreadIds: Set<String> = emptySet(),
    val launchPages: LaunchPagesIndex = LaunchPagesIndex(),
    val fill: MainListFill = MainListFill(),
    /** Orders the Threads shelf. The other sections keep their own order. */
    val threadOrder: RustThreadOrder = RustThreadOrder.LAST_ACTIVITY,
    /** Lists the threads by project. Null for the view with Priority and the Threads shelf. */
    val projectView: ProjectViewInput? = null,
)

/** The library failed while it made the list. The caller keeps the list it has. */
internal class ThreadListFailedException : IllegalStateException("The shared core failed to make the Threads list.")

/**
 * Makes the Threads list. The shared core decides which threads are listed, in which section and order, what is folded, and what the
 * read actions cover (goat2-client-core thread_groups). This adds what only the phone has: jobs, unsent tasks, labels and the paging text.
 */
fun buildThreadListV2Partition(input: ThreadListV2Input): ThreadListV2PartitionResult {
    val query = input.searchQuery.trim()
    val searching = query.isNotEmpty()
    val threadsById = input.threads.associateBy { it.id }
    val matches = if (searching) messageMatchesByListedId(input.messageMatchesByThreadId.values, threadsById.keys) else emptyMap()
    val layout = DirectThreadListPartitionUniFfi.partition(input.forCore(matches.keys))
    if (layout.hasFailed) throw ThreadListFailedException()
    val drafts = input.pendingDrafts.filter { draft -> pendingDraftInScope(draft, input) }
    // A row listed for its name or place opens where the person left off. The others open at the message that matched.
    val builder = ThreadListEntries(input, layout, threadsById, matches.filterKeys { !matchesNameOrPlace(threadsById.getValue(it), query.lowercase()) })
    if (searching) return builder.search(drafts.size)
    return builder.browse(drafts)
}

private class ThreadListEntries(
    private val input: ThreadListV2Input,
    private val layout: RustListLayout,
    private val threadsById: Map<String, ThreadSummary>,
    private val matchesById: Map<String, ThreadMessageSearchMatch>,
) {
    private val metaMap = input.metadataByThreadId
    private val entries = ArrayList<ThreadListV2Entry>(layout.items.size + 8)
    private val visible = ArrayList<ThreadSummary>()

    fun search(draftCount: Int): ThreadListV2PartitionResult {
        layout.items.forEach(::append)
        val canMore = input.isSearchFailed || input.isSearchPending || input.searchHasMore
        return ThreadListV2PartitionResult(
            entries = applyTrailingDividers(entries),
            visibleThreads = visible,
            priorityRootKeys = emptyMap(),
            priorityMarkAllPlan = PriorityReadPlan(),
            priorityClearReadPlan = PriorityReadPlan(),
            hiddenSettledCount = 0,
            settledTotalCount = 0,
            paging = ThreadListV2PagingState(
                hiddenCount = input.searchHiddenCount.coerceAtLeast(if (input.searchHasMore) 1 else 0),
                isLoading = input.isSearchPending,
                isFailed = input.isSearchFailed,
                canLoadMore = canMore,
                canShowLess = false,
                isSearchScope = true,
            ),
            unsentDraftCount = draftCount,
        )
    }

    fun browse(drafts: List<PendingThreadDraft>): ThreadListV2PartitionResult {
        val fill = fillScopeOf(input)
        val markAll = readPlan(layout.markAllRead).withUnloadedProjects(input)
        val clearRead = readPlan(layout.clearRead)
        // Pinned threads and the bots fold come first, then Priority, which the jobs are placed into.
        val top = layout.items.takeWhile { it.isAbovePriority }
        val priority = layout.items.drop(top.size).takeWhile { it.isInPriority }
        val rest = layout.items.drop(top.size + priority.size).filterNot { it == RustListItem.ThreadsDivider }
        top.forEach(::append)
        val hasPriority = appendPriority(priority.filterNot { it == RustListItem.PriorityHeader }, markAll, clearRead)

        val hasPinned = top.contains(RustListItem.PinnedHeader)
        val hasActive = drafts.isNotEmpty() || rest.firstOrNull() is RustListItem.Row
        if (layout.projects == null && (hasPinned || hasPriority) && hasActive) entries += ThreadListV2Entry.ThreadsDivider()
        drafts.forEachIndexed { index, draft ->
            entries += ThreadListV2Entry.PendingRow(draft = draft, showPendingDivider = index == 0, showTrailingDivider = false)
        }
        rest.forEach(::append)
        pastJobsRow(input)?.let(entries::add)

        return ThreadListV2PartitionResult(
            entries = applyTrailingDividers(entries),
            visibleThreads = visible,
            // While the list shows no Priority its holds stay as they are.
            priorityRootKeys = layout.everyPriority?.associate { it.scopeKey to it.isSettled } ?: input.priorityHolds,
            priorityMarkAllPlan = markAll,
            priorityClearReadPlan = clearRead,
            hiddenSettledCount = layout.hiddenSettledCount,
            settledTotalCount = layout.settledCount,
            paging = paging(fill),
            fill = fill,
            unsentDraftCount = drafts.size,
            groups = groups(),
            closedProjects = layout.projects?.closedKeys,
        )
    }

    /** Adds the Priority rows with the active jobs among them, and the jobs alone where there is no Priority. False when it added nothing. */
    private fun appendPriority(items: List<RustListItem>, markAll: PriorityReadPlan, clearRead: PriorityReadPlan): Boolean {
        val rows = items.filterIsInstance<RustListItem.Row>()
        val groups = items.filterIsInstance<RustListItem.LaunchGroup>().associateBy { it.coordinatorId }
        val placed = withJobs(rows.mapNotNull { row -> threadsById[row.threadId]?.let { (row.priorityRank ?: 2) to it } }, input, metaMap)
        if (placed.isEmpty()) return false
        if (layout.projects == null) {
            entries += ThreadListV2Entry.PriorityHeader(
                count = placed.size,
                rowThreadIds = rows.map { it.threadId },
                canMarkAllRead = markAll.hasReads,
                canClearRead = clearRead.hasReads || clearRead.releaseKeys.isNotEmpty(),
                hasPrioritySeam = input.hasPrioritySeam,
            )
        }
        val rowById = rows.associateBy { it.threadId }
        for ((thread, job) in placed) {
            if (job != null) entries += job
            val row = thread?.let { rowById[it.id] } ?: continue
            append(row)
            groups[row.threadId]?.let(::append)
        }
        return true
    }

    private fun append(item: RustListItem) {
        when (item) {
            RustListItem.PinnedHeader -> entries += ThreadListV2Entry.PinnedHeader()
            is RustListItem.BotsFoldHeader -> entries += ThreadListV2Entry.BotsFoldHeader(
                count = item.count,
                runningThreadKeys = item.runningThreadIds.mapNotNull { threadsById[it]?.let(::threadScopeKey) },
                expanded = item.expanded,
            )
            is RustListItem.BotsFoldRow -> threadsById[item.threadId]?.let { entries += botsFoldRow(item, it) }
            is RustListItem.Row -> threadsById[item.threadId]?.let { thread ->
                visible += thread
                entries += buildThreadRowEntry(thread, metaMap[thread.id], item, input, matchesById[thread.id])
            }
            is RustListItem.LaunchGroup -> threadsById[item.coordinatorId]?.let {
                entries += ThreadListV2Entry.LaunchGroupRow(it.id, threadScopeKey(it), 0, DirectThreadGroupsUniFfi.groupSummary(false, item.counts))
            }
            is RustListItem.ShelfHeader -> entries += ThreadListV2Entry.ShelfHeader(
                kind = when (item.shelf) {
                    RustListShelf.WORKING -> ThreadListV2ShelfKind.WORKING
                    RustListShelf.SETTLED -> ThreadListV2ShelfKind.SETTLED
                    RustListShelf.SNOOZED -> ThreadListV2ShelfKind.SNOOZED
                },
                count = item.count,
                isAtLeast = item.shelf == RustListShelf.SETTLED && !fillScopeOf(input).isComplete,
                expanded = item.expanded,
                disabled = !input.shelfPreferencesLoaded,
            )
            is RustListItem.ProjectHeader -> entries += ThreadListV2Entry.ProjectHeader(
                sectionKey = item.key,
                label = item.label,
                note = item.note,
                count = item.count,
                isAtLeast = item.isAtLeast,
                parts = DirectThreadGroupsUniFfi.groupSummary(false, item.counts).filterNot { it is RustGroupSummaryPart.Threads },
                expanded = item.expanded,
                disabled = !input.shelfPreferencesLoaded,
                groupIds = item.groupIds,
            )
            is RustListItem.ProjectMore -> entries += ThreadListV2Entry.ProjectMoreRow(item.key, projectPaging(item.paging), item.groupIds)
            // The phone places these itself, because its jobs and unsent tasks stand under them too.
            RustListItem.PriorityHeader, RustListItem.ThreadsDivider -> Unit
        }
    }

    private fun botsFoldRow(item: RustListItem.BotsFoldRow, thread: ThreadSummary): ThreadListV2Entry.BotsFoldRow {
        val bots = input.bots.filter { it.id == item.botId }
        return ThreadListV2Entry.BotsFoldRow(
            thread = thread,
            botName = item.botName,
            machineLabel = metaMap[thread.id]?.remoteMachineName?.takeIf { it.isNotBlank() }
                ?: if (input.hostCount > 1) input.hostLabelsById[thread.environmentId] ?: thread.environmentName.takeIf { it.isNotBlank() } else null,
            bot = bots.firstOrNull { it.rosterEnvironmentId == item.botMachineId } ?: bots.firstOrNull(),
        )
    }

    private fun projectPaging(from: RustListPaging) = ThreadListV2PagingState(
        hiddenCount = from.hidden,
        isLoading = from.isLoading,
        isFailed = from.isFailed,
        canLoadMore = from.offersMore,
        canShowLess = from.canShowLess,
        isAtLeast = from.isAtLeast,
        canFillMore = from.canFill,
        notShownCount = from.remaining,
    )

    private fun groups(): Map<String, LaunchedGroup> = LinkedHashMap<String, LaunchedGroup>().apply {
        for (group in layout.groups) {
            val coordinator = threadsById[group.coordinatorId] ?: continue
            put(coordinator.id, LaunchedGroup(coordinator, group.counts, group.childIds, input.launched.groupCounts[coordinator.id]?.groups.orEmpty()))
        }
    }

    private fun sequences(threadIds: List<String>): Map<String, Long> = threadIds.associateWith { metaMap[it]?.cardSequence ?: 0L }

    private fun readPlan(from: RustListReadPlan) = PriorityReadPlan(
        ThreadReadPlan(
            // A group read may be impossible, or leave out a child on another computer. The children stand here too, and each that no group
            // read covers is read alone (LaunchedThreadsClient.noteReads).
            sequences(from.threadIds + from.groups.flatMap { it.unseenChildIds }),
            from.groups.associate { group ->
                val counted = input.launched.groupCounts[group.coordinatorId]?.groups.orEmpty()
                group.coordinatorId to GroupRead(counted, sequences(group.unseenChildIds))
            },
        ),
        from.releaseKeys,
        from.rowKeyByThreadId,
    )

    private fun paging(fill: MainListScope): ThreadListV2PagingState {
        val projects = layout.projects
        val shelfHidden = if (projects != null) 0 else layout.hiddenIdleCount + if (input.settledShelfExpanded) layout.hiddenSettledCount else 0
        val hiddenBrowse = shelfHidden + input.unloadedMoreCount.coerceAtLeast(0)
        val canPageBrowse = projects != null || input.settledShelfExpanded || input.hasUnloadedMorePages || layout.settledCount == 0 || layout.hiddenIdleCount > 0
        // What a computer still sends or holds back stands behind the threads that are here.
        val waitsForFill = hiddenBrowse == 0 && when (projects) {
            null -> input.settledShelfExpanded || layout.settledCount == 0
            // Each project has its own last row. This one is for a failure that none of them shows.
            else -> !fill.isLoading && (fill.hasFailed && !projects.showsFailure || projects.hasMoreOutside)
        }
        return ThreadListV2PagingState(
            hiddenCount = hiddenBrowse,
            isLoading = input.isLoadingMore || waitsForFill && fill.isLoading,
            isFailed = input.isLoadMoreFailed || waitsForFill && fill.hasFailed,
            canLoadMore = canPageBrowse && (hiddenBrowse > 0 || input.isLoadingMore || input.isLoadMoreFailed) ||
                waitsForFill && (fill.isLoading || fill.hasFailed || fill.canLoadMore),
            canShowLess = projects == null && input.settledShelfExpanded && input.settledLimit > THREAD_LIST_V2_SETTLED_INITIAL_COUNT,
            isSearchScope = false,
            isAtLeast = !fill.isComplete,
            canFillMore = fill.canLoadMore,
        )
    }
}

private val RustListItem.isAbovePriority: Boolean
    get() = when (this) {
        RustListItem.PinnedHeader, is RustListItem.BotsFoldHeader, is RustListItem.BotsFoldRow -> true
        is RustListItem.Row -> section == RustListSection.PINNED
        // The line under a pinned coordinator. The one under a Priority row follows the header of Priority.
        is RustListItem.LaunchGroup -> true
        else -> false
    }

private val RustListItem.isInPriority: Boolean
    get() = this == RustListItem.PriorityHeader || this is RustListItem.LaunchGroup || this is RustListItem.Row && section == RustListSection.PRIORITY

internal fun buildThreadRowEntry(
    thread: ThreadSummary,
    meta: ThreadListItemMetadata?,
    row: RustListItem.Row,
    input: ThreadListV2Input,
    searchMatch: ThreadMessageSearchMatch?,
): ThreadListV2Entry.ThreadRow {
    val variant = if (row.variant == RustListVariant.CARD) ThreadListV2RowVariant.CARD else ThreadListV2RowVariant.SLIM
    val rawStatus = resolveRawStatus(thread, meta)
    val status = row.status.forRow()
    val statusWord = if (variant == ThreadListV2RowVariant.CARD) resolveThreadStatusWord(status) else null
    val reachability = resolveThreadMachineReachability(
        environmentId = thread.environmentId,
        onlineHostIds = input.onlineHostIds,
        offlineHostIds = input.offlineHostIds,
        hasHostCatalog = input.hasHostCatalog,
    )
    val isUnread = row.isUnread
    val isWoke = variant == ThreadListV2RowVariant.CARD && isThreadWoke(meta)
    val snoozeWakeLabel = if (row.isSnoozed) meta?.snoozedUntilLabel else null
    val timeLabel = when {
        snoozeWakeLabel != null -> ""
        variant == ThreadListV2RowVariant.CARD && (statusWord != null || isWoke || isUnread) -> ""
        else -> thread.updatedRelativeLabel
    }
    val folder = extractFolderName(meta?.projectWorkspaceRoot)
        ?: ThreadProjectLabel.folderLabel(null, thread.projectName)
    val folderAndOrigin = listOfNotNull(folder, meta?.originLabel?.takeIf { it.isNotBlank() }).distinct().joinToString(" · ")
    val lastError = if (
        variant == ThreadListV2RowVariant.CARD &&
        searchMatch == null &&
        (rawStatus == ThreadListStatus.FAILED || rawStatus == ThreadListStatus.LIMITED)
    ) {
        meta?.lastError?.takeIf { it.isNotBlank() }
    } else {
        null
    }
    return ThreadListV2Entry.ThreadRow(
        thread = thread,
        variant = variant,
        status = status,
        statusWord = statusWord,
        workingDurationLabel = if (status == ThreadListStatus.WORKING || status == ThreadListStatus.WAITING) {
            meta?.workingDurationLabel ?: thread.workingDurationLabel
        } else {
            null
        },
        isUnread = isUnread,
        isWoke = isWoke,
        isPinned = row.isPinned,
        isSnoozed = row.isSnoozed,
        snoozeWakeLabel = snoozeWakeLabel,
        timeLabel = timeLabel,
        depth = 0,
        providerId = thread.providerId ?: meta?.providerId,
        providerHistory = meta?.providerHistory.orEmpty(),
        folderAndOriginLabel = folderAndOrigin,
        historyArchive = if (variant == ThreadListV2RowVariant.SLIM) meta?.historyArchive else null,
        hasProject = folder != null,
        lastError = lastError,
        searchExcerpt = searchMatch?.snippet,
        searchMessageId = searchMatch?.let(::matchedMessageId),
        showWorktreeGlyph = !meta?.worktreePath.isNullOrBlank(),
        prControl = resolveThreadPrControl(thread, meta),
        machineLabel = if (input.hostCount > 1 && thread.environmentName.isNotBlank()) thread.environmentName else null,
        hasQueuedMessages = meta?.hasQueuedMessages == true,
        showTrailingDivider = false,
        isSettled = row.isSettled,
        canMoveUp = row.canMoveUp,
        canMoveDown = row.canMoveDown,
        childKind = null,
        autoReviewActive = thread.autoReviewActive,
        machineReachability = reachability,
    )
}
