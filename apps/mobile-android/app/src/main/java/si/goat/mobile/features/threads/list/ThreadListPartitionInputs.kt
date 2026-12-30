package si.goat.mobile.features.threads.list

import si.goat.mobile.core.ffi.RustJobThreadPlace
import si.goat.mobile.core.ffi.RustListBot
import si.goat.mobile.core.ffi.RustListFillGroup
import si.goat.mobile.core.ffi.RustListInput
import si.goat.mobile.core.ffi.RustListLaunchPage
import si.goat.mobile.core.ffi.RustListOrigin
import si.goat.mobile.core.ffi.RustListProjectFilterKey
import si.goat.mobile.core.ffi.RustListProjectView
import si.goat.mobile.core.ffi.RustListStatus
import si.goat.mobile.core.ffi.RustListThread
import si.goat.mobile.core.ffi.RustOrganizedParent
import si.goat.mobile.core.ffi.RustSectionMachine
import si.goat.mobile.core.ffi.RustSectionProject
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus

/** The list's input for the shared core. [matchedIds] are the threads a search found by their messages, in the order of the matches. */
internal fun ThreadListV2Input.forCore(matchedIds: Collection<String>): RustListInput {
    val matchPlace = HashMap<String, Int>().apply { matchedIds.forEach { put(it, size) } }
    // The core keeps the order it gets for threads that only their messages match.
    val ordered = if (matchPlace.isEmpty()) threads else threads.sortedBy { matchPlace[it.id] ?: Int.MAX_VALUE }
    val projectKey = selectedProjectKey?.let(::normalizeProjectKey)
    return RustListInput(
        threads = ordered.map { thread ->
            val meta = metadataByThreadId[thread.id]
            listThread(thread, meta).copy(
                machineId = machineOf(thread),
                projectFilterKey = projectKey?.let { projectGrouping.threadKey(thread, meta) },
                hostGroupCounts = launched.groupCounts[thread.id]?.counts,
                isBehindJob = isBehindJob(thread, meta),
                hasMessageMatch = thread.id in matchPlace,
            )
        },
        bots = bots.map(::listBot),
        nowMs = nowEpochMs,
        searchQuery = searchQuery,
        machineId = selectedMachineId,
        projectKey = projectKey,
        isDisjointScope = isDisjointScope,
        workingShelfEnabled = workingShelfEnabled,
        workingShelfExpanded = workingShelfExpanded,
        snoozedShelfExpanded = snoozedShelfExpanded,
        settledShelfExpanded = settledShelfExpanded,
        order = threadOrder,
        onScreenThreadIds = launched.onScreen,
        keptJobRowIds = launched.openRows,
        priorityHolds = priorityHolds,
        priorityReleases = priorityReleases,
        showBotThreads = showGoatBotThreads,
        heldBotThreadIds = heldBotThreadIds,
        botsFoldExpanded = botsFoldExpanded,
        pageLimit = settledLimit,
        pageOneLimit = pageOneLimit,
        launchPages = threads.mapNotNull(::launchPageOf),
        projectView = projectView?.let(::projectViewOf),
        showsJobs = true,
    )
}

/** Old saved threads name only the label of their machine. */
private fun ThreadListV2Input.machineOf(thread: ThreadSummary): String = thread.environmentId.trim().ifEmpty {
    hostLabelsById.entries.firstOrNull { it.value == thread.environmentName }?.key.orEmpty()
}

private fun ThreadListV2Input.launchPageOf(thread: ThreadSummary): RustListLaunchPage? {
    val unsent = maxOf(metadataByThreadId[thread.id]?.launchUnsentCount ?: 0, launchPages.unsentFor(thread) ?: 0)
    val total = launchPages.totalFor(thread) ?: thread.childrenTotal.takeIf { it > 0 }
    return if (unsent <= 0 && total == null) null else RustListLaunchPage(thread.id, unsent, total, launchPages.crossMachineFor(thread))
}

private fun ThreadListV2Input.isBehindJob(thread: ThreadSummary, meta: ThreadListItemMetadata?): Boolean {
    val job = thread.externalJob ?: return false
    if (!showsJobsOf(job.environmentId)) return false
    val isQuiet = childState(thread, meta) == ThreadListV2LaunchChildState.FINISHED
    return launched.jobs.placeOf(job, isQuiet, thread.isPinned) != RustJobThreadPlace.OWN_ROW
}

private fun ThreadListV2Input.projectViewOf(view: ProjectViewInput): RustListProjectView {
    fun nodeOf(environmentId: String) = environmentId.takeIf { it != view.homeId }
    val projects = projectGrouping.projects.filterNot { it.archived }
    return RustListProjectView(
        homeId = view.homeId,
        projects = projects.map {
            val card = it.card
            RustSectionProject(
                nodeOf(it.environmentId), it.id, card?.title ?: it.title, card?.hasCustomTitle == true, it.workspaceRoot, card?.repository, card?.createdMs,
                card?.updatedMs,
            )
        },
        machines = hostLabelsById.map { (id, name) -> RustSectionMachine(id, name) },
        closedKeys = view.closedKeys,
        limits = view.limits,
        hasUnloadedPages = hasUnloadedMorePages,
        fillGroups = fill.groups.map { RustListFillGroup(it.id, it.machineId, it.kind, it.projectId, it.counts.total, it.state, it.isStale) },
        fillMachines = if (fill.isActive) fill.topLevelMachineIds + fill.unknownMachineIds + fill.groups.map { it.machineId } else emptySet(),
        fillTopLevelMachines = fill.topLevelMachineIds,
        fillIsLoading = fill.status.isLoading,
        filterKeys = if (selectedProjectKey == null) emptyList() else projects.map { RustListProjectFilterKey(it.environmentId, it.id, projectGrouping.projectKey(it)) },
    )
}

internal fun listBot(bot: BotSummary) = RustListBot(bot.id, bot.name, bot.rosterEnvironmentId.orEmpty(), bot.sessionThreadId, bot.isMain)

/** What the card of [thread] says, without anything that depends on the list it stands in. */
internal fun listThread(thread: ThreadSummary, meta: ThreadListItemMetadata?): RustListThread {
    val status = RustListStatus.valueOf(resolveRawStatus(thread, meta).name)
    val isFork = meta?.launchedByKind == "fork" || meta?.lineageRelationship == "fork"
    val workKind = meta?.botWorkKind ?: "coding".takeIf { meta?.isCodingBotWork == true }
    val isSettled = meta?.isSettled ?: thread.isSettled
    val place = meta?.place
    return RustListThread(
        id = thread.id,
        machineId = thread.environmentId,
        machineName = thread.environmentName,
        title = thread.title,
        projectId = meta?.projectId?.let { HostScopedThreadId.parse(it).threadId }.orEmpty(),
        projectName = thread.projectName,
        projectFilterKey = null,
        groupKey = meta?.groupKey?.takeIf { it.isNotEmpty() },
        lastMessagePreview = thread.lastMessagePreview,
        isArchived = thread.isArchived,
        isPinned = thread.isPinned,
        pinOrderKey = meta?.pinOrderKey,
        activeOrderKey = meta?.activeOrderKey,
        sideChatOfThreadId = meta?.sideChatOfThreadId?.takeIf { it.isNotBlank() } ?: "unknown".takeIf { meta?.isSideChat == true },
        parentThreadId = meta?.directParentThreadId.takeUnless { isFork },
        lineageRelationship = meta?.lineageRelationship
            ?: "subagent".takeIf { meta != null && (meta.isSubagent || meta.isWorkerKind && !isFork && meta.launchedByKind != "launch") },
        organizedParent = when {
            meta?.launchedByDetached == true -> RustOrganizedParent.DETACHED
            meta?.organizedParentThreadId != null -> RustOrganizedParent.PARENT
            else -> RustOrganizedParent.UNSPECIFIED
        },
        organizedParentThreadId = meta?.organizedParentThreadId,
        launchOrigin = launchOriginOf(thread, meta),
        isBotSession = meta?.isBotSession == true,
        botWorkKind = workKind,
        botId = thread.botId,
        isHiddenBotObservation = meta?.isHiddenBotObservation == true,
        status = status,
        // A bot whose run asks something still works on it.
        isWorking = meta?.isWorkingShelfCandidate == true || workKind == "coding" && (meta?.hasActiveRun == true || thread.isRunning),
        hasQueuedSend = meta?.hasQueuedMessages == true,
        isUnread = isThreadUnread(thread, meta),
        isWoke = isThreadWoke(meta),
        isKeptActive = !thread.restsWhenIdle,
        isSettled = isSettled,
        snoozedUntilMs = meta?.snoozedUntilEpochMs ?: thread.snoozedUntilEpochMs,
        // A thread that is settled already can be shown as that, also when its computer cannot settle others.
        canSettle = meta?.settlementSupported != false || isSettled,
        canOperate = meta?.canOperate ?: true,
        childrenTotal = thread.childrenTotal,
        childrenRunning = thread.childrenRunning,
        childrenNeedsYou = thread.childrenNeedsYou,
        hostGroupCounts = null,
        isBehindJob = false,
        createdMs = meta?.createdAtEpochMs,
        updatedMs = thread.updatedEpochMs.takeIf { it > 0L },
        cardUpdatedMs = thread.cardUpdatedAtMs,
        lastPromptMs = meta?.lastPromptEpochMs,
        unsettledMs = meta?.unsettledEpochMs,
        activeRunStartedMs = thread.activeRunStartedAtMs,
        workspaceRoot = place?.workspaceRoot,
        cwd = place?.cwd.orEmpty(),
        worktreePath = meta?.worktreePath,
        hasCheckout = place?.hasCheckout == true,
        mainRoot = place?.mainRoot,
        repositoryKey = place?.repositoryKey,
        rootCommitSha = place?.rootCommitSha,
        latestUserMessageMs = place?.latestUserMessageMs,
        hasMessageMatch = false,
    )
}

private fun launchOriginOf(thread: ThreadSummary, meta: ThreadListItemMetadata?): RustListOrigin? {
    val launcherId = meta?.rawLaunchedByThreadId ?: meta?.launchedByThreadId?.takeIf { meta.launchedByKind != null }
    if (meta != null && (launcherId != null || meta.launchedByKind != null)) {
        val machine = meta.rawLaunchedByEnvironmentId ?: meta.launchedByEnvironmentId
        // The card of a task on the same machine names no machine, and the parser wrote the card's own. With it the task would count as remote.
        val isNamed = meta.launchedByVia != "delegate_task" || meta.isRemoteDelegatedChild || machine != thread.environmentId
        return RustListOrigin(meta.launchedByKind ?: "launch", launcherId.orEmpty(), machine.takeIf { isNamed }, meta.launchedByVia, meta.launchedByWorkKind)
    }
    if (meta?.launchedByDetached == true || meta?.organizedParentThreadId != null || meta?.directParentThreadId != null) return null
    // A thread from this phone's cache knows only the parent that was worked out for it.
    val parentId = (meta?.launchedByThreadId ?: thread.parentThreadId)?.takeIf { it.isNotBlank() } ?: return null
    return RustListOrigin("launch", parentId, meta?.launchedByEnvironmentId ?: thread.parentEnvironmentId, via = null, workKind = null)
}

internal fun RustListStatus.forRow(): ThreadListStatus = ThreadListStatus.valueOf(name)
