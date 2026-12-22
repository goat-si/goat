package si.goat.mobile.features.threads.list

import si.goat.mobile.features.threads.LaunchGroupKindCounts
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadProjectLabel
import si.goat.mobile.features.threads.formatLaunchGroupSummary
import si.goat.mobile.features.threads.isSubagentExcludedFromThreadsList
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.models.ThreadSummary

/**
 * Inputs for the pure Kotlin port of RN `buildThreadListV2Items` + `buildThreadListV2ListItems` +
 * `usePagedThreadList` (`features/threads/threadListV2.ts`, `threadListV2ListItems.ts`,
 * `useThreadListV2.ts`, `usePagedThreadList.ts`, `state/rustShellQueries.ts`).
 */
data class ThreadListV2Input(
    val threads: List<ThreadSummary>,
    val metadataByThreadId: Map<String, ThreadListItemMetadata> = emptyMap(),
    val pendingDrafts: List<PendingThreadDraft> = emptyList(),
    val selectedMachineId: String? = null,
    val selectedProjectKey: String? = null,
    val projectGrouping: ThreadProjectGrouping = ThreadProjectGrouping.Default,
    val hostLabelsById: Map<String, String> = emptyMap(),
    val hostCount: Int = hostLabelsById.size,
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
    val launchGroupsExpanded: Map<String, Boolean> = emptyMap(),
    val launchGroupLimits: Map<String, Int> = emptyMap(),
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
)

/** At most this many dots on a child-thread fold (`threadListV2LaunchFold.ts:311`). */
private const val MAX_LAUNCH_DOTS = 8

/**
 * Builds the RN-parity thread list composition, shelves, launch groups, Priority read plans,
 * and paging state (`threadListV2.ts`, `threadListV2ListItems.ts`, `usePagedThreadList.ts`).
 */
fun buildThreadListV2Partition(input: ThreadListV2Input): ThreadListV2PartitionResult {
    val query = input.searchQuery.trim()
    val searching = query.isNotEmpty()
    val metaMap = input.metadataByThreadId
    val knownBotSessions = ThreadsBotVisibility.knownBotSessionKeys(input.bots)
    val runningBotCoding = if (searching || input.isDisjointScope) {
        emptyList()
    } else {
        ThreadsBotVisibility.collectRunningBotCodingThreads(
            threads = input.threads,
            metaMap = metaMap,
            selectedMachineId = input.selectedMachineId,
            selectedProjectKey = input.selectedProjectKey,
            hostLabelsById = input.hostLabelsById,
            grouping = input.projectGrouping,
            heldThreadIds = input.heldBotThreadIds,
        )
    }
    val excludedIds = if (searching) {
        emptySet()
    } else {
        ThreadsBotVisibility.unlistedThreadIds(input.threads, metaMap, knownBotSessions, runningBotCoding, input.showGoatBotThreads)
    }

    val scopedAll = if (input.isDisjointScope) {
        emptyList()
    } else {
        input.threads.filter { thread ->
            val meta = metaMap[thread.id]
            thread.id !in excludedIds &&
                (!isSubagentExcludedFromThreadsList(meta) || meta?.isCodingBotWork == true || meta?.botWorkKind == "coding") &&
                isListable(thread, meta, showBotObservation = searching || input.showGoatBotThreads) &&
                threadMatchesMachine(thread, input.selectedMachineId, input.hostLabelsById) &&
                threadMatchesProject(thread, input.selectedProjectKey, input.projectGrouping, meta)
        }
    }

    // R5-07: On page 1 of a non-search browse view, always retain needs-you and running threads.
    val scoped = if (!searching && input.pageOneLimit != null) {
        retainPageOneNeedsYouAndRunning(
            scopedThreads = scopedAll,
            pageOneLimit = input.pageOneLimit,
            metadataByThreadId = metaMap,
            isDisjointScope = input.isDisjointScope,
        )
    } else {
        scopedAll
    }

    if (searching) {
        return buildSearchPartition(input, scoped, query)
    }

    // RN-parity parent-child launch fold (`packages/client-runtime/src/state/launchFold.ts`):
    // pinned threads & explicitly detached threads never fold; cycle-safe candidate tree is decided
    // bottom-up using `staysFoldedUnderLauncher` so live work never hides under snoozed launchers
    // and unsettled children never falsely promote settled parents into Priority.
    val listedById = LinkedHashMap<String, ThreadSummary>(scoped.size)
    val listedByEnvAndRawId = HashMap<Pair<String, String>, ThreadSummary>(scoped.size)
    val listedByRawIdUnique = HashMap<String, ThreadSummary?>(scoped.size)
    for (thread in scoped) {
        listedById[thread.id] = thread
        val (canonEnv, rawId) = normalizeThreadRefParts(thread.id, thread.environmentId)
        val effectiveEnv = canonEnv.ifBlank { thread.environmentId.trim() }
        if (rawId.isNotEmpty()) {
            if (effectiveEnv.isNotEmpty()) {
                listedByEnvAndRawId.putIfAbsent(effectiveEnv to rawId, thread)
            }
            if (thread.environmentId.isNotBlank() && thread.environmentId.trim() != effectiveEnv) {
                listedByEnvAndRawId.putIfAbsent(thread.environmentId.trim() to rawId, thread)
            }
            listedByRawIdUnique[rawId] = if (rawId in listedByRawIdUnique) null else thread
        }
    }
    // RN `launchFold.ts:95,140-165`: hidden subagent rows bridge launched children up to the first visible ancestor.
    val subagentParentByEnvAndRaw = HashMap<Pair<String, String>, Pair<String, String>>()
    for (thread in input.threads) {
        val meta = metaMap[thread.id]
        if (!isSubagentExcludedFromThreadsList(meta)) continue
        val (subEnv, subRaw) = normalizeThreadRefParts(thread.id, thread.environmentId)
        if (subRaw.isEmpty()) continue
        val rawOwner = meta?.directParentThreadId?.trim()?.takeIf { it.isNotEmpty() }
            ?: meta?.launchedByThreadId?.trim()?.takeIf { it.isNotEmpty() }
            ?: meta?.rawLaunchedByThreadId?.trim()?.takeIf { it.isNotEmpty() }
            ?: thread.parentThreadId?.trim()?.takeIf { it.isNotEmpty() }
            ?: continue
        val ownerEnvHint = if (!meta?.directParentThreadId.isNullOrBlank()) {
            subEnv.ifBlank { thread.environmentId.trim() }
        } else {
            meta?.launchedByEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
                ?: meta?.rawLaunchedByEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
                ?: thread.parentEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
                ?: ""
        }
        val (ownerEnv, ownerRaw) = normalizeThreadRefParts(rawOwner, ownerEnvHint)
        if (ownerRaw.isNotEmpty()) {
            subagentParentByEnvAndRaw[subEnv to subRaw] = ownerEnv to ownerRaw
        }
    }
    fun lookupListedByRef(env: String, rawId: String): String? {
        if (rawId.isEmpty()) return null
        if (env.isNotEmpty()) {
            listedByEnvAndRawId[env to rawId]?.let { return it.id }
            val scopedId = si.goat.mobile.core.models.HostScopedThreadId.format(env, rawId)
            if (scopedId in listedById) return scopedId
            return null
        }
        return listedByRawIdUnique[rawId]?.id
    }
    fun walkHiddenSubagent(startEnv: String, startRaw: String): String? {
        if (subagentParentByEnvAndRaw.isEmpty() || startRaw.isEmpty()) return null
        var curEnv = startEnv
        var curRaw = startRaw
        val visited = HashSet<Pair<String, String>>(4)
        while (visited.add(curEnv to curRaw)) {
            val next = if (curEnv.isNotEmpty()) {
                subagentParentByEnvAndRaw[curEnv to curRaw]
            } else {
                val matches = subagentParentByEnvAndRaw.entries.filter { it.key.second == curRaw }
                if (matches.size == 1) matches.first().value else null
            } ?: break
            val (targetEnv, targetRaw) = next
            if (targetEnv.isNotEmpty()) {
                lookupListedByRef(targetEnv, targetRaw)?.let { return it }
            } else {
                if (curEnv.isNotEmpty()) lookupListedByRef(curEnv, targetRaw)?.let { return it }
                listedByRawIdUnique[targetRaw]?.id?.let { return it }
            }
            curEnv = targetEnv
            curRaw = targetRaw
        }
        return null
    }
    fun resolveNaturalParentTarget(thread: ThreadSummary): String? {
        val meta = metaMap[thread.id]
        val rawCandidate = meta?.launchedByThreadId?.trim()?.takeIf { it.isNotEmpty() }
            ?: thread.parentThreadId?.trim()?.takeIf { it.isNotEmpty() }
            ?: return null
        val explicitEnvFromFields = meta?.launchedByEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: thread.parentEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
        val (parsedExplicitEnv, candRaw) = normalizeThreadRefParts(rawCandidate, explicitEnvFromFields.orEmpty())
        val explicitEnv = parsedExplicitEnv.ifBlank { explicitEnvFromFields.orEmpty() }
        if (explicitEnv.isNotEmpty()) {
            listedById[rawCandidate]?.takeIf { it.environmentId.trim() == explicitEnv }?.let { return it.id }
            lookupListedByRef(explicitEnv, candRaw)?.let { return it }
            return walkHiddenSubagent(explicitEnv, candRaw)
        }
        // No explicit parent environment on wire: prefer same machine first, then unambiguous cross-machine match
        // (matching iOS Build 18 AA3A5473 `resolveLauncherTarget` parity for remote fleet grandchildren).
        val localEnv = thread.environmentId.trim()
        if (localEnv.isNotEmpty()) {
            lookupListedByRef(localEnv, candRaw)?.let { return it }
            walkHiddenSubagent(localEnv, candRaw)?.let { return it }
        }
        listedByRawIdUnique[candRaw]?.takeIf { it.id != thread.id }?.let { return it.id }
        listedById[rawCandidate]?.takeIf {
            it.id != thread.id && (it.environmentId.trim() == localEnv || listedByRawIdUnique[candRaw] != null)
        }?.let { return it.id }
        return walkHiddenSubagent("", candRaw)
    }
    fun resolveParentTarget(thread: ThreadSummary): String? {
        if (thread.isPinned) return null
        val meta = metaMap[thread.id]
        if (meta?.launchedByDetached == true) return null
        return resolveNaturalParentTarget(thread)
    }
    val dsuParent = HashMap<String, String>(scoped.size)
    fun findRoot(id: String): String {
        var root = id
        while (true) {
            val next = dsuParent[root] ?: break
            root = next
        }
        var curr = id
        while (curr != root) {
            val next = dsuParent[curr] ?: break
            dsuParent[curr] = root
            curr = next
        }
        return root
    }
    val candidateParent = HashMap<String, String>(scoped.size)
    val candidateChildren = LinkedHashMap<String, MutableList<String>>()
    val unfoldedCountByParentId = hashMapOf<String, Int>()
    for (thread in scoped) {
        val parentId = resolveParentTarget(thread)
        if (parentId != null && parentId != thread.id) {
            val parentRoot = findRoot(parentId)
            if (parentRoot != thread.id) {
                dsuParent[thread.id] = parentRoot
                candidateParent[thread.id] = parentId
                candidateChildren.getOrPut(parentId) { mutableListOf() }.add(thread.id)
            }
        } else if (thread.isPinned || metaMap[thread.id]?.launchedByDetached == true) {
            val naturalParentId = resolveNaturalParentTarget(thread)
            if (naturalParentId != null && naturalParentId != thread.id) {
                unfoldedCountByParentId[naturalParentId] = (unfoldedCountByParentId[naturalParentId] ?: 0) + 1
            }
        }
    }
    val childrenByParentId = linkedMapOf<String, MutableList<ThreadSummary>>()
    val foldedChildIds = hashSetOf<String>()
    val liftByThreadId = mutableMapOf<String, ThreadListV2LaunchLift>()
    val subtreeLiftById = HashMap<String, ThreadListV2LaunchLift?>(scoped.size)
    fun decideFold(id: String): ThreadListV2LaunchLift? {
        val thread = listedById[id] ?: return null
        val parentMeta = metaMap[id]
        val launcherSnoozed = isThreadSnoozed(thread, parentMeta, input.nowEpochMs)
        val launcherSettled = isThreadSettled(thread, parentMeta)
        var below: ThreadListV2LaunchLift? = null
        for (childId in candidateChildren[id].orEmpty()) {
            val child = listedById[childId] ?: continue
            val childMeta = metaMap[childId]
            val rawChildLift = decideFold(childId)
            val isRemoteTask = childMeta?.isRemoteDelegatedChild == true
            val effectiveLift = if (isRemoteTask) {
                rawChildLift?.takeIf {
                    it == ThreadListV2LaunchLift.APPROVAL || it == ThreadListV2LaunchLift.INPUT
                }
            } else {
                rawChildLift
            }
            if (!staysFoldedUnderLauncher(
                    childLift = effectiveLift,
                    childSettled = isRemoteTask || isThreadSettled(child, childMeta),
                    launcherSnoozed = launcherSnoozed,
                    launcherSettled = launcherSettled,
                )
            ) {
                unfoldedCountByParentId[id] = (unfoldedCountByParentId[id] ?: 0) + 1
                continue
            }
            foldedChildIds.add(childId)
            childrenByParentId.getOrPut(id) { mutableListOf() }.add(child)
            below = moreUrgentLaunchLift(below, effectiveLift)
        }
        if (below != null) liftByThreadId[id] = below
        val own = ownLaunchLiftFor(
            thread = thread,
            meta = parentMeta,
            canFoldUnseen = id in candidateParent,
            nowEpochMs = input.nowEpochMs,
        )
        val combined = moreUrgentLaunchLift(own, below)
        subtreeLiftById[id] = combined
        return combined
    }
    for (thread in scoped) {
        if (thread.id !in candidateParent) decideFold(thread.id)
    }
    fun launchChildRank(thread: ThreadSummary): Int = when (subtreeLiftById[thread.id]) {
        ThreadListV2LaunchLift.APPROVAL, ThreadListV2LaunchLift.INPUT -> 0
        ThreadListV2LaunchLift.WORKING -> 1
        ThreadListV2LaunchLift.UNSEEN, null -> 2
    }
    for (siblings in childrenByParentId.values) {
        if (siblings.size > 1) {
            siblings.sortWith(
                compareBy<ThreadSummary> { launchChildRank(it) }
                    .thenByDescending { resolvePromptTimestampMs(it, metaMap[it.id]) }
                    .thenBy { threadScopeKey(it) },
            )
        }
    }
    val roots = scoped.filterNot { it.id in foldedChildIds }

    val priority = mutableListOf<Pair<Int, ThreadSummary>>()
    val pinned = mutableListOf<ThreadSummary>()
    val active = mutableListOf<ThreadSummary>()
    val working = mutableListOf<ThreadSummary>()
    val snoozed = mutableListOf<ThreadSummary>()
    val settled = mutableListOf<ThreadSummary>()

    for (thread in roots) {
        val meta = metaMap[thread.id]
        val key = threadScopeKey(thread)
        val isSnoozed = isThreadSnoozed(thread, meta, input.nowEpochMs)
        val isSettled = isThreadSettled(thread, meta)
        val rawRank = resolvePriorityRank(thread, meta, liftByThreadId[thread.id])
        val heldRank = applyPriorityHold(
            rank = rawRank,
            key = key,
            isSettled = isSettled,
            holds = input.priorityHolds,
            released = key in input.priorityReleases,
        )
        when {
            isSnoozed -> snoozed += thread
            heldRank != null -> priority += heldRank to thread
            isSettled -> settled += thread
            thread.isPinned -> pinned += thread
            input.workingShelfEnabled && meta?.isWorkingShelfCandidate == true -> working += thread
            else -> active += thread
        }
    }

    val orderedPriority = priority.sortedWith(
        compareBy<Pair<Int, ThreadSummary>> { it.first }
            .thenByDescending { (_, thread) ->
                resolvePromptTimestampMs(thread, metaMap[thread.id])
            }
            .thenBy { (_, thread) -> threadScopeKey(thread) },
    ).map { it.second }
    val orderedPinned = pinned.sortedWith(pinnedThreadOrder(metaMap))
    val orderedActive = active.sortedWith(
        compareBy<ThreadSummary> { metaMap[it.id]?.activeOrderKey ?: "\uFFFF" }
            .thenByDescending { resolveActiveAnchorTimestampMs(it, metaMap[it.id]) }
            .thenBy { it.id }
            .thenBy { it.environmentId },
    )
    val orderedWorking = working.sortedWith(compareByDescending<ThreadSummary> { it.updatedEpochMs }.thenBy { it.id })
    val orderedSnoozed = snoozed.sortedWith(
        compareBy<ThreadSummary> { metaMap[it.id]?.snoozedUntilEpochMs ?: it.snoozedUntilEpochMs ?: Long.MAX_VALUE }.thenBy { it.id },
    )
    val orderedSettled = settled.sortedWith(
        compareByDescending<ThreadSummary> { metaMap[it.id]?.settledEpochMs ?: it.updatedEpochMs }.thenBy { it.id },
    )

    val pagedSettled = orderedSettled.take(input.settledLimit.coerceAtLeast(0))
    val hiddenSettledCount = (orderedSettled.size - pagedSettled.size).coerceAtLeast(0)
    val settledTotal = orderedSettled.size
    val scopedDrafts = input.pendingDrafts.filter { draft -> pendingDraftInScope(draft, input) }

    val markAllPlan = buildMarkAllReadPlan(orderedPriority, childrenByParentId, metaMap)
    val clearReadPlan = buildClearReadPlan(orderedPriority, childrenByParentId, liftByThreadId, metaMap)
    val priorityRootKeys = orderedPriority.associate { threadScopeKey(it) to isThreadSettled(it, metaMap[it.id]) }

    val entries = ArrayList<ThreadListV2Entry>(scoped.size + 8)
    val visibleThreads = ArrayList<ThreadSummary>(scoped.size)

    val appendedThreadIds = HashSet<String>(scoped.size)

    fun appendWithLaunches(
        thread: ThreadSummary,
        variant: ThreadListV2RowVariant,
        snoozedRow: Boolean,
        pinnedRow: Boolean,
        depth: Int,
        canMoveUp: Boolean = false,
        canMoveDown: Boolean = false,
    ) {
        if (!appendedThreadIds.add(thread.id)) return
        visibleThreads += thread
        entries += buildThreadRowEntry(
            thread = thread,
            meta = metaMap[thread.id],
            variant = variant,
            lift = liftByThreadId[thread.id],
            snoozedRow = snoozedRow,
            pinnedRow = pinnedRow,
            depth = depth,
            input = input,
            searchMatch = null,
            canMoveUp = canMoveUp,
            canMoveDown = canMoveDown,
        )
        val parentKey = threadScopeKey(thread)
        val children = childrenByParentId[thread.id].orEmpty()
        val pageUnsent = input.launchPages.unsentFor(thread)
        val unsent = maxOf(metaMap[thread.id]?.launchUnsentCount ?: 0, pageUnsent ?: 0)
        val hostTotal = input.launchPages.totalFor(thread) ?: thread.childrenTotal.takeIf { it > 0 }
        val hostCrossMachine = input.launchPages.crossMachineFor(thread)
        val unfoldedCount = unfoldedCountByParentId[thread.id] ?: 0
        val sameMachineLoaded = children.count { it.environmentId == thread.environmentId }
        val resolvedCounts = resolveLauncherChildCounts(
            loadedCount = children.size,
            sqliteTotal = children.size,
            unsent = unsent,
            hostTotal = hostTotal,
            hostCrossMachine = hostCrossMachine,
            unfoldedCount = unfoldedCount,
            sameMachineLoadedCount = sameMachineLoaded,
        )
        val totalCount = resolvedCounts.totalCount
        if (totalCount <= 0) return
        val expanded = isLaunchGroupExpandedFor(thread, parentKey, input.launchGroupsExpanded)
        val loadedStates = children.map { child ->
            when (subtreeLiftById[child.id]) {
                ThreadListV2LaunchLift.APPROVAL, ThreadListV2LaunchLift.INPUT -> ThreadListV2LaunchChildState.ATTENTION
                ThreadListV2LaunchLift.WORKING -> ThreadListV2LaunchChildState.WORKING
                ThreadListV2LaunchLift.UNSEEN, null -> childState(child, metaMap[child.id])
            }
        }
        var loadedAttentionCount = 0
        var loadedWorkingCount = 0
        for (state in loadedStates) {
            when (state) {
                ThreadListV2LaunchChildState.ATTENTION -> loadedAttentionCount++
                ThreadListV2LaunchChildState.WORKING -> loadedWorkingCount++
                ThreadListV2LaunchChildState.FINISHED -> Unit
            }
        }
        val attentionCount = minOf(totalCount, maxOf(loadedAttentionCount, thread.childrenNeedsYou))
        val runningCount = minOf(
            (totalCount - attentionCount).coerceAtLeast(0),
            maxOf(loadedWorkingCount, thread.childrenRunning),
        )
        // The host's counts stand in for the children this phone has not loaded (`threadListV2LaunchFold.ts:440-452`).
        val maxDots = minOf(MAX_LAUNCH_DOTS, totalCount)
        val unloaded = (totalCount - loadedStates.size).coerceAtLeast(0)
        val extraAttention = (attentionCount - loadedAttentionCount).coerceIn(0, unloaded)
        val extraWorking = (runningCount - loadedWorkingCount).coerceIn(0, unloaded - extraAttention)
        val states = ArrayList<ThreadListV2LaunchChildState>(maxDots).apply {
            fun fill(state: ThreadListV2LaunchChildState, count: Int) = repeat(minOf(count, maxDots - size)) { add(state) }
            addAll(loadedStates.take(maxDots))
            fill(ThreadListV2LaunchChildState.ATTENTION, extraAttention)
            fill(ThreadListV2LaunchChildState.WORKING, extraWorking)
            fill(ThreadListV2LaunchChildState.FINISHED, unloaded - extraAttention - extraWorking)
        }
        val kindCounts = LaunchGroupKindCounts(
            totalCount = totalCount,
            subthreadCount = totalCount,
            subagentCount = 0,
            attentionCount = attentionCount,
            workingCount = runningCount,
        )
        entries += ThreadListV2Entry.LaunchGroupRow(
            parentKey = parentKey,
            depth = depth,
            label = formatLaunchGroupSummary(kindCounts),
            states = states,
            expanded = expanded,
            disabled = !input.shelfPreferencesLoaded,
            loaded = children.size,
            kindCounts = kindCounts,
        )
        if (!expanded) return
        val limit = launchGroupLimitFor(thread, parentKey, input.launchGroupLimits)
        val shown = children.take(limit)
        for (child in shown) {
            val childMeta = metaMap[child.id]
            val childSnoozed = isThreadSnoozed(child, childMeta, input.nowEpochMs)
            val childSlim = childSnoozed || (isThreadSettled(child, childMeta) && variant == ThreadListV2RowVariant.SLIM)
            appendWithLaunches(
                thread = child,
                variant = if (childSlim) ThreadListV2RowVariant.SLIM else ThreadListV2RowVariant.CARD,
                snoozedRow = childSnoozed,
                pinnedRow = false,
                depth = depth + 1,
            )
        }
        val remaining = (totalCount - shown.size).coerceAtLeast(0)
        if (remaining > 0) {
            entries += ThreadListV2Entry.LaunchMoreRow(parentKey = parentKey, depth = depth, hidden = remaining)
        }
    }

    if (runningBotCoding.isNotEmpty()) {
        entries += ThreadListV2Entry.BotsFoldHeader(
            count = runningBotCoding.size,
            runningThreadKeys = runningBotCoding.take(8).map(::threadScopeKey),
            expanded = input.botsFoldExpanded,
        )
        if (input.botsFoldExpanded) {
            val allThreadsById = input.threads.associateBy { it.id }
            for (botThread in runningBotCoding) {
                val bot = ThreadsBotVisibility.resolveDispatchingBot(
                    thread = botThread,
                    allThreadsById = allThreadsById,
                    metaMap = metaMap,
                    bots = input.bots,
                )
                val botMeta = metaMap[botThread.id]
                val machineLabel = botMeta?.remoteMachineName?.takeIf { it.isNotBlank() }
                    ?: if (input.hostCount > 1) {
                        input.hostLabelsById[botThread.environmentId] ?: botThread.environmentName.takeIf { it.isNotBlank() }
                    } else {
                        null
                    }
                entries += ThreadListV2Entry.BotsFoldRow(
                    thread = botThread,
                    botName = ThreadsBotVisibility.botLabel(bot, input.bots),
                    machineLabel = machineLabel,
                    bot = bot,
                )
            }
        }
    }

    if (orderedPriority.isNotEmpty()) {
        entries += ThreadListV2Entry.PriorityHeader(
            count = orderedPriority.size,
            rowThreadIds = orderedPriority.map { it.id },
            canMarkAllRead = markAllPlan.markReadThreadIds.isNotEmpty(),
            canClearRead = clearReadPlan.markReadThreadIds.isNotEmpty() || clearReadPlan.releaseKeys.isNotEmpty(),
            hasPrioritySeam = input.hasPrioritySeam,
        )
        for (thread in orderedPriority) {
            appendWithLaunches(thread, ThreadListV2RowVariant.CARD, snoozedRow = false, pinnedRow = thread.isPinned, depth = 0)
        }
    }

    val hasActiveBlock = scopedDrafts.isNotEmpty() || orderedPinned.isNotEmpty() || orderedActive.isNotEmpty()
    if (orderedPriority.isNotEmpty() && hasActiveBlock) {
        entries += ThreadListV2Entry.ThreadsDivider()
    }
    scopedDrafts.forEachIndexed { index, draft ->
        entries += ThreadListV2Entry.PendingRow(draft = draft, showPendingDivider = index == 0, showTrailingDivider = false)
    }
    orderedPinned.forEachIndexed { index, thread ->
        appendWithLaunches(
            thread = thread,
            variant = ThreadListV2RowVariant.CARD,
            snoozedRow = false,
            pinnedRow = true,
            depth = 0,
            canMoveUp = index > 0,
            canMoveDown = index < orderedPinned.lastIndex,
        )
    }
    orderedActive.forEachIndexed { index, thread ->
        appendWithLaunches(
            thread = thread,
            variant = ThreadListV2RowVariant.CARD,
            snoozedRow = false,
            pinnedRow = false,
            depth = 0,
            canMoveUp = index > 0,
            canMoveDown = index < orderedActive.lastIndex,
        )
    }

    val shelfDisabled = !input.shelfPreferencesLoaded
    if (orderedWorking.isNotEmpty()) {
        entries += ThreadListV2Entry.ShelfHeader(
            kind = ThreadListV2ShelfKind.WORKING,
            count = orderedWorking.size,
            expanded = input.workingShelfExpanded,
            disabled = shelfDisabled,
        )
        if (input.workingShelfExpanded) {
            for (thread in orderedWorking) {
                appendWithLaunches(thread, ThreadListV2RowVariant.CARD, snoozedRow = false, pinnedRow = false, depth = 0)
            }
        }
    }
    if (orderedSnoozed.isNotEmpty()) {
        entries += ThreadListV2Entry.ShelfHeader(
            kind = ThreadListV2ShelfKind.SNOOZED,
            count = orderedSnoozed.size,
            expanded = input.snoozedShelfExpanded,
            disabled = shelfDisabled,
        )
        if (input.snoozedShelfExpanded) {
            for (thread in orderedSnoozed) {
                appendWithLaunches(thread, ThreadListV2RowVariant.SLIM, snoozedRow = true, pinnedRow = false, depth = 0)
            }
        }
    }
    if (settledTotal > 0) {
        entries += ThreadListV2Entry.ShelfHeader(
            kind = ThreadListV2ShelfKind.SETTLED,
            count = settledTotal,
            expanded = input.settledShelfExpanded,
            disabled = shelfDisabled,
        )
        if (input.settledShelfExpanded) {
            for (thread in pagedSettled) {
                appendWithLaunches(thread, ThreadListV2RowVariant.SLIM, snoozedRow = false, pinnedRow = false, depth = 0)
            }
        }
    }

    val hiddenBrowse = (if (input.settledShelfExpanded) hiddenSettledCount else 0) + input.unloadedMoreCount.coerceAtLeast(0)
    val canPageBrowse = input.settledShelfExpanded || input.hasUnloadedMorePages || settledTotal == 0
    val canLoadMore = canPageBrowse && (hiddenBrowse > 0 || input.isLoadingMore || input.isLoadMoreFailed)
    val canShowLess = input.settledShelfExpanded && input.settledLimit > THREAD_LIST_V2_SETTLED_INITIAL_COUNT

    return ThreadListV2PartitionResult(
        entries = applyTrailingDividers(entries),
        visibleThreads = visibleThreads,
        priorityRootKeys = priorityRootKeys,
        priorityMarkAllPlan = markAllPlan,
        priorityClearReadPlan = clearReadPlan,
        hiddenSettledCount = hiddenSettledCount,
        settledTotalCount = settledTotal,
        paging = ThreadListV2PagingState(
            hiddenCount = hiddenBrowse,
            isLoading = input.isLoadingMore,
            isFailed = input.isLoadMoreFailed,
            canLoadMore = canLoadMore,
            canShowLess = canShowLess,
            isSearchScope = false,
        ),
        unsentDraftCount = scopedDrafts.size,
    )
}

private fun buildSearchPartition(
    input: ThreadListV2Input,
    scoped: List<ThreadSummary>,
    query: String,
): ThreadListV2PartitionResult {
    val metaMap = input.metadataByThreadId
    val titleMatches = rankThreadsForSearch(scoped, query)
    val titleIds = titleMatches.mapTo(HashSet()) { it.id }
    val scopedById = scoped.associateBy { it.id }
    // A row listed for its name or place opens where the person left off. The others open at the message that matched.
    val matchByListedId = messageMatchesByListedId(input.messageMatchesByThreadId.values, scopedById.keys)
        .filterKeys { !matchesNameOrPlace(scopedById.getValue(it), query.lowercase()) }
    val contentOnly = matchByListedId.keys.filter { it !in titleIds }.mapNotNull(scopedById::get)
    val combined = titleMatches + contentOnly

    val entries = combined.map { thread ->
        val meta = metaMap[thread.id]
        val isSnoozed = isThreadSnoozed(meta, input.nowEpochMs)
        val isSlim = isSnoozed || isThreadSettled(meta)
        buildThreadRowEntry(
            thread = thread,
            meta = meta,
            variant = if (isSlim) ThreadListV2RowVariant.SLIM else ThreadListV2RowVariant.CARD,
            lift = null,
            snoozedRow = isSnoozed,
            pinnedRow = thread.isPinned && !isSlim,
            depth = 0,
            input = input,
            searchMatch = matchByListedId[thread.id],
        )
    }

    val scopedDraftCount = input.pendingDrafts.count { draft -> pendingDraftInScope(draft, input) }
    val searchCanMore = input.isSearchFailed || input.isSearchPending || input.searchHasMore
    return ThreadListV2PartitionResult(
        entries = applyTrailingDividers(entries),
        visibleThreads = combined,
        priorityRootKeys = emptyMap(),
        priorityMarkAllPlan = PriorityReadPlan(emptyList(), emptyList()),
        priorityClearReadPlan = PriorityReadPlan(emptyList(), emptyList()),
        hiddenSettledCount = 0,
        settledTotalCount = 0,
        paging = ThreadListV2PagingState(
            hiddenCount = input.searchHiddenCount.coerceAtLeast(if (input.searchHasMore) 1 else 0),
            isLoading = input.isSearchPending,
            isFailed = input.isSearchFailed,
            canLoadMore = searchCanMore,
            canShowLess = false,
            isSearchScope = true,
        ),
        unsentDraftCount = scopedDraftCount,
    )
}

private fun buildThreadRowEntry(
    thread: ThreadSummary,
    meta: ThreadListItemMetadata?,
    variant: ThreadListV2RowVariant,
    lift: ThreadListV2LaunchLift?,
    snoozedRow: Boolean,
    pinnedRow: Boolean,
    depth: Int,
    input: ThreadListV2Input,
    searchMatch: ThreadMessageSearchMatch?,
    canMoveUp: Boolean = false,
    canMoveDown: Boolean = false,
): ThreadListV2Entry.ThreadRow {
    val rawStatus = resolveRawStatus(thread, meta)
    val status = liftStatus(rawStatus, lift)
    val statusWord = if (variant == ThreadListV2RowVariant.CARD) resolveThreadStatusWord(status) else null
    val isUnread = isThreadUnread(thread, meta) || lift == ThreadListV2LaunchLift.UNSEEN
    val isWoke = variant == ThreadListV2RowVariant.CARD && isThreadWoke(meta)
    val snoozeWakeLabel = if (snoozedRow) meta?.snoozedUntilLabel else null
    val timeLabel = when {
        snoozeWakeLabel != null -> ""
        variant == ThreadListV2RowVariant.CARD && (statusWord != null || isWoke || isUnread) -> ""
        else -> thread.updatedRelativeLabel
    }
    val folder = extractFolderName(meta?.projectWorkspaceRoot)
        ?: ThreadProjectLabel.folderLabel(null, thread.projectName)
    val folderAndOrigin = listOfNotNull(folder, meta?.originLabel?.takeIf { it.isNotBlank() }).joinToString(" · ")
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
        isPinned = pinnedRow,
        isSnoozed = snoozedRow,
        snoozeWakeLabel = snoozeWakeLabel,
        timeLabel = timeLabel,
        depth = depth,
        providerId = meta?.providerId ?: thread.providerId,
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
        isSettled = isThreadSettled(thread, meta),
        canMoveUp = canMoveUp,
        canMoveDown = canMoveDown,
        childKind = null,
    )
}
