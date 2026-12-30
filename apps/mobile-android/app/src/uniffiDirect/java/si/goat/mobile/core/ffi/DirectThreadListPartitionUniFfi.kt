package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiBotLaunchOrigin
import expo.modules.goatpenrs.core.FfiBotRosterEntry
import expo.modules.goatpenrs.core.FfiBotVisibilityThread
import expo.modules.goatpenrs.core.FfiBotsFoldHoldEntry
import expo.modules.goatpenrs.core.FfiFillGroupId
import expo.modules.goatpenrs.core.FfiFillState
import expo.modules.goatpenrs.core.FfiGroupCounts
import expo.modules.goatpenrs.core.FfiLaunchPageMetadata
import expo.modules.goatpenrs.core.FfiMainGroupKind
import expo.modules.goatpenrs.core.FfiOrganizedParentMode
import expo.modules.goatpenrs.core.FfiSectionMachine
import expo.modules.goatpenrs.core.FfiSectionProject
import expo.modules.goatpenrs.core.FfiSectionRepository
import expo.modules.goatpenrs.core.FfiSectionRepositoryOrigin
import expo.modules.goatpenrs.core.FfiThreadListFillGroup
import expo.modules.goatpenrs.core.FfiThreadListHoldEntry
import expo.modules.goatpenrs.core.FfiThreadListItem
import expo.modules.goatpenrs.core.FfiThreadListJobPlacement
import expo.modules.goatpenrs.core.FfiThreadListPartitionInput
import expo.modules.goatpenrs.core.FfiThreadListPriorityReadPlan
import expo.modules.goatpenrs.core.FfiThreadListProjectFilterKey
import expo.modules.goatpenrs.core.FfiThreadListProjectLimit
import expo.modules.goatpenrs.core.FfiThreadListProjectViewInput
import expo.modules.goatpenrs.core.FfiThreadListShelfPreferences
import expo.modules.goatpenrs.core.FfiThreadListStatus
import expo.modules.goatpenrs.core.FfiThreadListThreadInput
import expo.modules.goatpenrs.core.FfiThreadOrder
import expo.modules.goatpenrs.core.botVisibilityHiddenThreadIds
import expo.modules.goatpenrs.core.botVisibilityKnownSessionKeys
import expo.modules.goatpenrs.core.botVisibilityRunningCodingThreads
import expo.modules.goatpenrs.core.botsFoldHoldNote
import expo.modules.goatpenrs.core.threadListV2Partition

/** partition_ffi.rs and bot_visibility_ffi.rs through the generated bindings. */
internal object DirectThreadListPartitionUniFfi : ThreadListPartitionFfi {
    override fun partition(input: RustListInput): RustListLayout {
        val layout = threadListV2Partition(input.toFfi())
        return RustListLayout(
            items = layout.items.map(::item),
            everyPriority = layout.everyPriority?.map { RustListPriorityRoot(it.threadId, it.scopeKey, it.settled) },
            settledCount = layout.settledCount.toInt(), hiddenSettledCount = layout.hiddenSettledCount.toInt(), hiddenIdleCount = layout.hiddenIdleCount.toInt(),
            groups = layout.launchGroups.map { RustListLaunchGroup(it.parentId, counts(it.counts), it.childIds) },
            markAllRead = plan(layout.markAllReadPlan), clearRead = plan(layout.clearReadPlan),
            projects = layout.projectsState?.let { RustListProjects(it.closedKeys.toSet(), it.showsFailure, it.hasMoreOutside) },
            hasFailed = layout.panicRecovered,
        )
    }

    override fun threadIdsHiddenByBots(threads: List<RustListThread>, bots: List<RustListBot>, showBotThreads: Boolean, nowMs: Long): Set<String> {
        val seen = threads.map { it.toBotThread(nowMs) }
        val folded = botVisibilityRunningCodingThreads(seen, null, showBotThreads, emptyList())
        return botVisibilityHiddenThreadIds(seen, botVisibilityKnownSessionKeys(bots.map { it.toFfi() }), !showBotThreads, folded).toSet()
    }

    override fun runningBotThreadIds(threads: List<RustListThread>, nowMs: Long): List<String> =
        botVisibilityRunningCodingThreads(threads.map { it.toBotThread(nowMs) }, null, false, emptyList())

    override fun noteBotsFold(current: List<RustBotsFoldHold>, runningIds: List<String>, nowMs: Long, holdMs: Long): List<RustBotsFoldHold> =
        botsFoldHoldNote(current.map { FfiBotsFoldHoldEntry(it.threadId, it.untilMs) }, runningIds, nowMs, holdMs).map { RustBotsFoldHold(it.threadId, it.holdUntilMs) }
}

private fun unsigned(value: Int): UInt = value.coerceAtLeast(0).toUInt()
private fun counts(from: FfiGroupCounts) = RustGroupCounts(from.total.toLong(), from.running.toLong(), from.needsYou.toLong(), from.unread.toLong())
private fun groupId(from: FfiFillGroupId) = RustFillGroupId(from.hostId, from.nodeId, from.groupKey)

private fun plan(from: FfiThreadListPriorityReadPlan) = RustListReadPlan(
    from.markReadThreadIds, from.groups.map { RustListReadGroup(it.coordinatorId, it.unseenChildIds) }, from.releaseKeys,
    from.rowKeyByThreadId.associate { it.key to it.value },
)

private fun item(from: FfiThreadListItem): RustListItem = when (from) {
    is FfiThreadListItem.PinnedHeader -> RustListItem.PinnedHeader
    is FfiThreadListItem.BotsFoldHeader -> RustListItem.BotsFoldHeader(from.header.count.toInt(), from.header.runningThreadIds, from.header.expanded)
    is FfiThreadListItem.BotsFoldRow -> RustListItem.BotsFoldRow(from.row.threadId, from.row.resolvedBotId, from.row.resolvedBotMachineId, from.row.botName)
    is FfiThreadListItem.PriorityHeader -> RustListItem.PriorityHeader
    is FfiThreadListItem.ThreadsDivider -> RustListItem.ThreadsDivider
    is FfiThreadListItem.Row -> from.row.let {
        RustListItem.Row(
            it.threadId, RustListSection.valueOf(it.section.name), RustListVariant.valueOf(it.variant.name), RustListStatus.valueOf(it.effectiveStatus.name),
            it.snoozed, it.pinned, it.settled, it.isUnread, it.canMoveUp, it.canMoveDown, it.priorityRank?.toInt(),
        )
    }
    is FfiThreadListItem.LaunchGroup -> RustListItem.LaunchGroup(from.group.parentId, counts(from.group.counts))
    is FfiThreadListItem.ShelfHeader -> RustListItem.ShelfHeader(RustListShelf.valueOf(from.shelf.name), from.count.toInt(), from.expanded)
    is FfiThreadListItem.ProjectHeader -> from.header.let {
        RustListItem.ProjectHeader(it.key, it.label, it.note, it.count.toInt(), it.isAtLeast, counts(it.counts), it.isExpanded, it.groupIds.map(::groupId))
    }
    is FfiThreadListItem.ProjectMore -> from.more.let { more ->
        val paging = more.paging.let {
            RustListPaging(it.hidden.toInt(), it.remaining.toInt(), it.isLoading, it.isFailed, it.canShowLess, it.offersMore, it.isAtLeast, it.canFill)
        }
        RustListItem.ProjectMore(more.key, paging, more.groupIds.map(::groupId))
    }
}

private fun RustListOrigin.toFfi() = FfiBotLaunchOrigin(kind, threadId, environmentId, via, workKind)
private fun RustListBot.toFfi() = FfiBotRosterEntry(id, name, machineId, activeThreadId, isMain)

private fun RustListThread.toBotThread(nowMs: Long) = FfiBotVisibilityThread(
    id = id, machineId = machineId, isArchived = isArchived, isPinned = isPinned, isSnoozed = snoozedUntilMs != null && snoozedUntilMs > nowMs,
    sideChatOfThreadId = sideChatOfThreadId, parentThreadId = parentThreadId, lineageParentThreadId = null, lineageRelationship = lineageRelationship,
    launchOrigin = launchOrigin?.toFfi(), launchedBy = null, botSession = isBotSession, botWorkKind = botWorkKind, botId = botId,
    isHiddenBotObservation = isHiddenBotObservation, status = FfiThreadListStatus.valueOf(status.name), isWorking = isWorking,
    isWaiting = status == RustListStatus.WAITING, activeRunStartedAtMs = activeRunStartedMs, updatedAtMs = updatedMs, lastPromptAtMs = lastPromptMs,
)

private fun RustListThread.toFfi() = FfiThreadListThreadInput(
    id = id, machineId = machineId, machineName = machineName, title = title, projectId = projectId, projectName = projectName,
    projectFilterKey = projectFilterKey, groupKey = groupKey, lastMessagePreview = lastMessagePreview, isArchived = isArchived, isPinned = isPinned,
    pinOrderKey = pinOrderKey, activeOrderKey = activeOrderKey, sideChatOfThreadId = sideChatOfThreadId, parentThreadId = parentThreadId,
    lineageParentThreadId = null, lineageRelationship = lineageRelationship, isProviderNative = false,
    organizedParentMode = FfiOrganizedParentMode.valueOf(organizedParent.name), organizedParentThreadId = organizedParentThreadId,
    launchOrigin = launchOrigin?.toFfi(), launchedBy = null, launchedByVia = null, launchedByEnvironmentId = null,
    botSession = isBotSession, botWorkKind = botWorkKind, botId = botId, isHiddenBotObservation = isHiddenBotObservation,
    status = FfiThreadListStatus.valueOf(status.name), needsInput = status == RustListStatus.INPUT, hasChildAttention = false, isWorking = isWorking,
    isWaiting = status == RustListStatus.WAITING, hasQueuedSend = hasQueuedSend, unreadCount = if (isUnread) 1u else 0u, isMarkedUnread = false,
    isWoke = isWoke, isKeptActive = isKeptActive, settled = isSettled, snoozedUntilMs = snoozedUntilMs, raisedHandWhileSnoozed = false,
    supportsSnooze = true, supportsSettlement = canSettle, canOperate = canOperate, keepsReads = false,
    hostChildrenTotal = unsigned(childrenTotal), hostChildrenRunning = unsigned(childrenRunning), hostChildrenNeedsYou = unsigned(childrenNeedsYou),
    hostGroupCounts = hostGroupCounts?.let { FfiGroupCounts(it.total.toULong(), it.running.toULong(), it.needsYou.toULong(), it.unread.toULong()) },
    jobPlacement = if (isBehindJob) FfiThreadListJobPlacement.HIDDEN_BEHIND_JOB else FfiThreadListJobPlacement.OWN_ROW,
    createdAtMs = createdMs, updatedAtMs = updatedMs, cardUpdatedAtMs = cardUpdatedMs, lastPromptAtMs = lastPromptMs, unsettledAtMs = unsettledMs,
    activeRunStartedAtMs = activeRunStartedMs, workspaceRoot = workspaceRoot, cwd = cwd, worktreePath = worktreePath, hasCheckoutReport = hasCheckout,
    checkoutMainRoot = mainRoot, repositoryKey = repositoryKey, rootCommitSha = rootCommitSha, latestUserMessageMs = latestUserMessageMs,
    hasMessageSearchMatch = hasMessageMatch,
)

private fun RustSectionRepository.toFfi() =
    FfiSectionRepository(canonicalKey, displayName, name, rootPath, originKey?.let { FfiSectionRepositoryOrigin(it, originName) })

private fun RustListProjectView.toFfi() = FfiThreadListProjectViewInput(
    homeId = homeId,
    projects = projects.map { FfiSectionProject(it.nodeId, it.id, it.title, it.hasCustomTitle, it.workspaceRoot, it.repository?.toFfi(), it.createdMs, it.updatedMs) },
    machines = machines.map { FfiSectionMachine(it.nodeId, it.name) }, closedKeys = closedKeys?.toList(),
    limits = limits.map { (key, limit) -> FfiThreadListProjectLimit(key, unsigned(limit)) }, hasUnloadedPages = hasUnloadedPages,
    fillGroups = fillGroups.map {
        FfiThreadListFillGroup(
            FfiFillGroupId(it.id.hostId, it.id.nodeId, it.id.groupKey), it.machineId, FfiMainGroupKind.valueOf(it.kind.name), it.projectId,
            it.total.coerceAtLeast(0L).toULong(), FfiFillState.valueOf(it.state.name), it.isStale,
        )
    },
    fillMachines = fillMachines.toList(), fillTopLevelMachines = fillTopLevelMachines.toList(), fillIsLoading = fillIsLoading,
    projectFilterKeys = filterKeys.map { FfiThreadListProjectFilterKey(it.machineId, it.projectId, it.key) },
)

private fun RustListInput.toFfi() = FfiThreadListPartitionInput(
    threads = threads.map { it.toFfi() }, bots = bots.map { it.toFfi() }, nowMs = nowMs, searchQuery = searchQuery, keepsUnmatchedSearchRows = false,
    machineId = machineId, projectKey = projectKey, isDisjointScope = isDisjointScope, keepCrossProjectActiveWork = true,
    preferences = FfiThreadListShelfPreferences(
        workingShelfEnabled, workingShelfExpanded, snoozedShelfExpanded, settledShelfExpanded, FfiThreadOrder.valueOf(order.name),
    ),
    selectedThreadId = null, onScreenThreadIds = onScreenThreadIds.toList(), keptJobRowIds = keptJobRowIds.toList(),
    priorityHolds = priorityHolds.map { (key, settled) -> FfiThreadListHoldEntry(key, settled) }, priorityReleases = priorityReleases.toList(),
    hidesGoatBotThreads = !showBotThreads, knownBotSessionThreadIds = emptyList(), heldBotThreadIds = heldBotThreadIds.toList(),
    botsFoldExpanded = botsFoldExpanded, pageLimit = unsigned(pageLimit), pageOneLimit = pageOneLimit?.let(::unsigned),
    launchPages = launchPages.map { FfiLaunchPageMetadata(it.parentId, null, unsigned(it.unsent), it.hostTotal?.let(::unsigned), it.isCrossMachine) },
    launcherRollups = emptyList(), projectView = projectView?.toFfi(), showsJobs = showsJobs,
)
