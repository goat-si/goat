package si.goat.mobile.features.threads.list

import si.goat.mobile.core.ffi.RustPriorityRow
import si.goat.mobile.core.ffi.hasReason
import si.goat.mobile.core.ffi.RustPriorityLift
import si.goat.mobile.core.ffi.DirectThreadReadsUniFfi
import si.goat.mobile.core.ffi.DirectThreadListUniFfi
import si.goat.mobile.core.ffi.RustMainGroupKind
import si.goat.mobile.core.ffi.RustOrderedThread
import si.goat.mobile.core.ffi.RustThreadOrder
import si.goat.mobile.core.rpc.ThreadItemIds
import si.goat.mobile.features.threads.launched.CoordinatorCounts
import si.goat.mobile.features.threads.launched.GroupRead
import si.goat.mobile.features.threads.launched.ThreadReadPlan
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadProjectLabel
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.models.ThreadSummary

/**
 * Pure Kotlin port of RN `rustShellQueries.ts:710-757` & `threadListV2.ts:481-500` (R5-07):
 * on page 1 of a non-disjoint, non-search browse view, needs-you and running threads in scope
 * are ALWAYS retained even when older than the page-1 chronological window. Disjoint
 * machine+project scopes return strictly empty (zero active leakage).
 */
fun retainPageOneNeedsYouAndRunning(
    scopedThreads: List<ThreadSummary>,
    pageOneLimit: Int,
    metadataByThreadId: Map<String, ThreadListItemMetadata>,
    isDisjointScope: Boolean,
): List<ThreadSummary> {
    if (isDisjointScope) return emptyList()
    val sorted = scopedThreads.sortedWith(
        compareByDescending<ThreadSummary> { it.updatedEpochMs }.thenBy { it.id },
    )
    val pageOne = sorted.take(pageOneLimit.coerceAtLeast(0))
    val seen = pageOne.mapTo(HashSet()) { it.id }
    val extras = sorted.filter { thread ->
        // Pinned threads stand at the top of the list, so page one keeps them as well.
        thread.id !in seen && (thread.isPinned || isNeedsYouOrRunning(thread, metadataByThreadId[thread.id]))
    }
    return pageOne + extras
}

/**
 * Pure Kotlin port of RN exact-title search promotion (R5-06, `rustShellQueries.ts:564-578`,
 * `threadListV2.ts:503-512,624-639`): exact case-insensitive title match ranks first regardless
 * of recency, followed by prefix, title substring, and metadata matches.
 */
fun rankThreadsForSearch(
    candidates: List<ThreadSummary>,
    rawQuery: String,
): List<ThreadSummary> {
    val needle = rawQuery.trim().lowercase()
    if (needle.isEmpty()) return candidates
    return candidates
        .mapNotNull { thread ->
            val rank = searchMatchTier(thread, needle) ?: return@mapNotNull null
            rank to thread
        }
        .sortedWith(
            compareBy<Pair<Int, ThreadSummary>> { it.first }
                .thenByDescending { it.second.updatedEpochMs }
                .thenBy { it.second.title.lowercase() }
                .thenBy { it.second.id },
        )
        .map { it.second }
}

private fun searchMatchTier(thread: ThreadSummary, needle: String): Int? {
    val title = thread.title.trim().lowercase()
    return when {
        title == needle -> 0
        title.startsWith(needle) -> 1
        title.contains(needle) -> 2
        matchesNameOrPlace(thread, needle) || thread.lastMessagePreview.lowercase().contains(needle) -> 3
        else -> null
    }
}

/** Whether the title, project or machine of [thread] has [needle], which is in lower case (RN threadSearch.ts:258-279). */
internal fun matchesNameOrPlace(thread: ThreadSummary, needle: String): Boolean =
    listOf(thread.title, thread.projectName, thread.environmentName).any { needle in it.lowercase() }

/**
 * The matches by the id their thread has in the list. A host names the thread by its own id, while a listed one also
 * carries its machine.
 */
internal fun messageMatchesByListedId(
    matches: Collection<ThreadMessageSearchMatch>,
    listedIds: Set<String>,
): Map<String, ThreadMessageSearchMatch> = buildMap {
    for (match in matches) {
        val named = HostScopedThreadId.parse(match.threadId, match.environmentId)
        val id = listOf(match.threadId, HostScopedThreadId.format(named.environmentId, named.threadId)).firstOrNull { it in listedIds }
        if (id != null) putIfAbsent(id, match)
    }
}

/** The message to open the thread at, or null when the host named none: its reader then fills in "hit-" and a number. */
internal fun matchedMessageId(match: ThreadMessageSearchMatch): String? =
    match.messageId.takeUnless { it.isBlank() || it.startsWith("hit-") || match.source == "title" }?.let { ThreadItemIds.wanted(it, match.runId) }

internal fun resolveRawStatus(thread: ThreadSummary, meta: ThreadListItemMetadata?): ThreadListStatus =
    ThreadsLiveStatusReconciler.resolveLiveRawStatus(thread, meta)

internal fun liftStatus(status: ThreadListStatus, lift: ThreadListV2LaunchLift?): ThreadListStatus = when {
    status == ThreadListStatus.APPROVAL || lift == ThreadListV2LaunchLift.APPROVAL -> ThreadListStatus.APPROVAL
    status == ThreadListStatus.INPUT || lift == ThreadListV2LaunchLift.INPUT -> ThreadListStatus.INPUT
    status == ThreadListStatus.REQUEST -> ThreadListStatus.REQUEST
    status == ThreadListStatus.WORKING || lift == ThreadListV2LaunchLift.WORKING -> ThreadListStatus.WORKING
    else -> status
}

internal fun isNeedsYouOrRunning(thread: ThreadSummary, meta: ThreadListItemMetadata?): Boolean {
    val status = resolveRawStatus(thread, meta)
    return status == ThreadListStatus.APPROVAL ||
        status == ThreadListStatus.INPUT ||
        status == ThreadListStatus.REQUEST ||
        status == ThreadListStatus.WORKING ||
        status == ThreadListStatus.WAITING ||
        thread.needsAttention ||
        thread.isRunning
}

internal fun isListable(thread: ThreadSummary, meta: ThreadListItemMetadata?, showBotObservation: Boolean): Boolean {
    if (thread.isArchived) return false
    if (meta == null) return true
    if (meta.isSubagent && !meta.isCodingBotWork) return false
    if (meta.isSideChat) return false
    if (!showBotObservation && meta.isHiddenBotObservation) return false
    return true
}

internal fun isThreadSnoozed(thread: ThreadSummary, meta: ThreadListItemMetadata?, nowEpochMs: Long): Boolean {
    val until = meta?.snoozedUntilEpochMs ?: thread.snoozedUntilEpochMs
    return until != null && until > nowEpochMs
}

internal fun isThreadSnoozed(meta: ThreadListItemMetadata?, nowEpochMs: Long): Boolean =
    meta?.snoozedUntilEpochMs != null && meta.snoozedUntilEpochMs > nowEpochMs

internal fun isThreadSettled(thread: ThreadSummary, meta: ThreadListItemMetadata?): Boolean =
    if (meta != null) meta.isSettled && !meta.hasQueuedMessages else thread.isSettled

internal fun isThreadSettled(meta: ThreadListItemMetadata?): Boolean =
    meta?.isSettled == true && !meta.hasQueuedMessages

internal fun isThreadUnread(thread: ThreadSummary, meta: ThreadListItemMetadata?): Boolean =
    meta?.hasUnseenCompletion ?: (thread.unreadCount > 0)

internal fun isThreadWoke(meta: ThreadListItemMetadata?): Boolean {
    val woke = meta?.wokeAtEpochMs ?: return false
    if (meta.isSettled) return false
    val visited = meta.lastVisitedAtEpochMs
    return visited == null || visited < woke
}

/**
 * RN `threadLastPromptAt` (`packages/goat2-client/src/shared/threadSort.ts:34-43`):
 * For wire-parsed cards (`hasParsedPromptTimestamp == true`), strictly returns `lastPromptEpochMs ?: 0L`
 * and NEVER falls back to `lastActivityAt` / `updatedAt`. Synthetic test fixtures without wire metadata
 * fall back to `createdAtEpochMs ?: updatedEpochMs`.
 */
internal fun resolvePromptTimestampMs(thread: ThreadSummary, meta: ThreadListItemMetadata?): Long = when {
    meta?.hasParsedPromptTimestamp == true -> meta.lastPromptEpochMs ?: 0L
    meta?.lastPromptEpochMs != null -> meta.lastPromptEpochMs
    else -> meta?.createdAtEpochMs ?: thread.updatedEpochMs
}

/** RN `activeThreadAnchorTimestampMs` (`threadSort.ts:183-192`): `max(lastPromptAt, unsettledAt)`. */
internal fun resolveActiveAnchorTimestampMs(thread: ThreadSummary, meta: ThreadListItemMetadata?): Long =
    maxOf(resolvePromptTimestampMs(thread, meta), meta?.unsettledEpochMs ?: 0L)

/** RN `sortPinnedThreadsByOrderKey` (`threadSort.ts:382-388`): keyless pinned rows sort by `createdAt` desc. */
internal fun resolvePinnedCreatedTimestampMs(thread: ThreadSummary, meta: ThreadListItemMetadata?): Long = when {
    meta?.hasParsedPromptTimestamp == true -> meta.createdAtEpochMs ?: 0L
    meta?.createdAtEpochMs != null -> meta.createdAtEpochMs
    else -> thread.updatedEpochMs
}

/**
 * RN `staysFoldedUnderLauncher` (`packages/shared/src/threadLaunchState.ts:95-104`):
 * Live work under a snoozed launcher, or unsettled finished/unread work under a settled launcher,
 * keeps its own top-level row so nothing hides and settled parents are never falsely promoted.
 */
internal fun staysFoldedUnderLauncher(
    childLift: ThreadListV2LaunchLift?,
    childSettled: Boolean,
    launcherSnoozed: Boolean,
    launcherSettled: Boolean,
): Boolean {
    if (childLift != null && launcherSnoozed) return false
    val finished = childLift == null || childLift == ThreadListV2LaunchLift.UNSEEN
    return !(finished && launcherSettled && !childSettled)
}

internal fun moreUrgentLaunchLift(
    left: ThreadListV2LaunchLift?,
    right: ThreadListV2LaunchLift?,
): ThreadListV2LaunchLift? = when {
    left == null -> right
    right == null -> left
    left.ordinal <= right.ordinal -> left
    else -> right
}

internal fun ownLaunchLiftFor(
    thread: ThreadSummary,
    meta: ThreadListItemMetadata?,
    canFoldUnseen: Boolean,
    nowEpochMs: Long,
): ThreadListV2LaunchLift? {
    val status = resolveRawStatus(thread, meta)
    return when {
        status == ThreadListStatus.APPROVAL -> ThreadListV2LaunchLift.APPROVAL
        status == ThreadListStatus.INPUT -> ThreadListV2LaunchLift.INPUT
        status == ThreadListStatus.WORKING || status == ThreadListStatus.WAITING -> ThreadListV2LaunchLift.WORKING
        canFoldUnseen && !isThreadSnoozed(thread, meta, nowEpochMs) && (isThreadUnread(thread, meta) || isThreadWoke(meta)) ->
            ThreadListV2LaunchLift.UNSEEN
        else -> null
    }
}

/** The rows of [threads] that Priority shows, in its order, each with its rank. The rules are in the shared core (priority.rs). */
internal fun placeInPriority(
    threads: List<ThreadSummary>,
    metaMap: Map<String, ThreadListItemMetadata>,
    liftByThreadId: Map<String, ThreadListV2LaunchLift>,
    /** The settled state a row had when Priority last showed it, by scope key. */
    holds: Map<String, Boolean> = emptyMap(),
): List<Pair<Int, ThreadSummary>> {
    if (threads.isEmpty()) return emptyList()
    val rows = threads.map { thread ->
        val meta = metaMap[thread.id]
        val status = resolveRawStatus(thread, meta)
        val key = threadScopeKey(thread)
        RustPriorityRow(
            key = key,
            needsPerson = status == ThreadListStatus.APPROVAL || status == ThreadListStatus.INPUT,
            isRemoteTask = meta?.isRemoteDelegatedChild == true,
            isRunning = status == ThreadListStatus.WORKING || status == ThreadListStatus.WAITING,
            isUnread = isThreadUnread(thread, meta) || isThreadWoke(meta),
            launchLift = liftByThreadId[thread.id]?.let { RustPriorityLift.valueOf(it.name) },
            isSettled = isThreadSettled(thread, meta),
            heldSettled = holds[key],
            promptedAtMs = resolvePromptTimestampMs(thread, meta),
        )
    }
    val asked = rows.indices.filter { rows[it].hasReason }
    if (asked.isEmpty()) return emptyList()
    return DirectThreadReadsUniFfi.placePriorityRows(asked.map(rows::get)).map { it.rank to threads[asked[it.row]] }
}

internal fun computeLaunchLifts(
    childrenByParentId: Map<String, List<ThreadSummary>>,
    metaMap: Map<String, ThreadListItemMetadata>,
): Map<String, ThreadListV2LaunchLift> {
    val result = mutableMapOf<String, ThreadListV2LaunchLift>()
    fun liftFor(parentId: String): ThreadListV2LaunchLift? {
        if (parentId in result) return result[parentId]
        val children = childrenByParentId[parentId].orEmpty()
        var best: ThreadListV2LaunchLift? = null
        for (child in children) {
            val childMeta = metaMap[child.id]
            val childLift = liftFor(child.id)
            val status = liftStatus(resolveRawStatus(child, childMeta), childLift)
            val candidate = when {
                status == ThreadListStatus.APPROVAL -> ThreadListV2LaunchLift.APPROVAL
                status == ThreadListStatus.INPUT -> ThreadListV2LaunchLift.INPUT
                status == ThreadListStatus.WORKING || status == ThreadListStatus.WAITING -> ThreadListV2LaunchLift.WORKING
                isThreadUnread(child, childMeta) || childLift == ThreadListV2LaunchLift.UNSEEN -> ThreadListV2LaunchLift.UNSEEN
                else -> null
            }
            if (candidate != null && (best == null || candidate.ordinal < best.ordinal)) {
                best = candidate
            }
        }
        if (best != null) result[parentId] = best
        return best
    }
    childrenByParentId.keys.forEach { liftFor(it) }
    return result
}

internal fun childState(thread: ThreadSummary, meta: ThreadListItemMetadata?): ThreadListV2LaunchChildState {
    val status = resolveRawStatus(thread, meta)
    return when (status) {
        ThreadListStatus.APPROVAL, ThreadListStatus.INPUT, ThreadListStatus.REQUEST -> ThreadListV2LaunchChildState.ATTENTION
        ThreadListStatus.WORKING, ThreadListStatus.WAITING -> ThreadListV2LaunchChildState.WORKING
        else -> ThreadListV2LaunchChildState.FINISHED
    }
}

private fun collectFoldedDescendants(
    rootId: String,
    childrenByParentId: Map<String, List<ThreadSummary>>,
): List<ThreadSummary> {
    val out = ArrayList<ThreadSummary>()
    val stack = ArrayDeque<String>()
    val visited = HashSet<String>()
    visited.add(rootId)
    stack.addLast(rootId)
    while (stack.isNotEmpty()) {
        val current = stack.removeFirst()
        for (child in childrenByParentId[current].orEmpty()) {
            if (visited.add(child.id)) {
                out.add(child)
                stack.addLast(child.id)
            }
        }
    }
    return out
}

private fun shownSequences(threadIds: Collection<String>, metaMap: Map<String, ThreadListItemMetadata>): Map<String, Long> =
    threadIds.associateWith { metaMap[it]?.cardSequence ?: 0L }

/** Notes the row of [root] for all its threads, and each coordinator under it whose computer counts unread threads. */
private fun noteReads(
    root: ThreadSummary, childrenByParentId: Map<String, List<ThreadSummary>>, metaMap: Map<String, ThreadListItemMetadata>,
    groupCounts: Map<String, CoordinatorCounts>, groups: MutableMap<String, GroupRead>, rows: MutableMap<String, String>,
) {
    for (thread in listOf(root) + collectFoldedDescendants(root.id, childrenByParentId)) {
        rows[thread.id] = threadScopeKey(root)
        val counted = groupCounts[thread.id]?.takeIf { it.counts.unread > 0L } ?: continue
        if (metaMap[thread.id]?.canOperate != false) groups[thread.id] = GroupRead(counted.groups, shownSequences(childrenByParentId[thread.id].orEmpty().map { it.id }, metaMap))
    }
}

internal fun buildMarkAllReadPlan(
    priorityRoots: List<ThreadSummary>,
    childrenByParentId: Map<String, List<ThreadSummary>>,
    metaMap: Map<String, ThreadListItemMetadata>,
    groupCounts: Map<String, CoordinatorCounts> = emptyMap(),
): PriorityReadPlan {
    val markIds = linkedSetOf<String>()
    val releaseKeys = linkedSetOf<String>()
    val rows = HashMap<String, String>()
    val groups = LinkedHashMap<String, GroupRead>()
    for (root in priorityRoots) {
        val meta = metaMap[root.id]
        noteReads(root, childrenByParentId, metaMap, groupCounts, groups, rows)
        if (root.id in groups) releaseKeys += threadScopeKey(root)
        val canOperate = meta?.canOperate ?: true
        if (canOperate && (isThreadUnread(root, meta) || isThreadWoke(meta))) {
            markIds += root.id
            releaseKeys += threadScopeKey(root)
        }
        for (child in collectFoldedDescendants(root.id, childrenByParentId)) {
            val childMeta = metaMap[child.id]
            if ((childMeta?.canOperate ?: true) && isThreadUnread(child, childMeta)) {
                markIds += child.id
                releaseKeys += threadScopeKey(root)
            }
        }
    }
    return PriorityReadPlan(ThreadReadPlan(shownSequences(markIds, metaMap), groups), releaseKeys.toList(), rows)
}

/**
 * Adds the projects whose unread threads this phone does not all hold. The computer reads every unread thread of such a project, so one with a
 * loaded unread thread that stays unread, as a pinned one does, is left out.
 */
internal fun PriorityReadPlan.withUnloadedProjects(input: ThreadListV2Input): PriorityReadPlan {
    val counted = input.launched.unreadProjects
    if (!hasReads || counted.isEmpty()) return this
    class Held(val example: ThreadSummary) { var unread = 0L; var isWhole = true }
    val held = HashMap<Pair<String, String>, Held>()
    for (thread in input.threads) {
        val meta = input.metadataByThreadId[thread.id]
        val key = meta?.groupKey.orEmpty()
        if (key.isEmpty() || thread.isArchived) continue
        val group = held.getOrPut(thread.environmentId to key) { Held(thread) }
        if (!isThreadUnread(thread, meta)) continue
        group.unread++
        if (thread.id !in reads.threads) group.isWhole = false
    }
    val wanted = counted.filter { group ->
        val known = held[group.machineId to group.group.groupKey]
        val isInScope = (input.selectedMachineId == null || group.machineId == input.selectedMachineId) && (
            input.selectedProjectKey == null || known != null &&
                threadMatchesProject(known.example, input.selectedProjectKey, input.projectGrouping, input.metadataByThreadId[known.example.id])
            )
        isInScope && known?.isWhole != false && group.group.counts.unread > (known?.unread ?: 0L)
    }
    if (wanted.isEmpty()) return this
    val groups = wanted.groupBy { it.group.groupKey }.mapValues { (_, groups) -> GroupRead(groups) }
    // No row of Priority stands for them, so none comes back when the read fails.
    return copy(reads = reads.copy(groups = reads.groups + groups), rowKeyByThreadId = rowKeyByThreadId + groups.keys.associateWith { "" })
}

internal fun buildClearReadPlan(
    priorityRoots: List<ThreadSummary>,
    childrenByParentId: Map<String, List<ThreadSummary>>,
    liftByThreadId: Map<String, ThreadListV2LaunchLift>,
    metaMap: Map<String, ThreadListItemMetadata>,
    groupCounts: Map<String, CoordinatorCounts> = emptyMap(),
): PriorityReadPlan {
    val markIds = linkedSetOf<String>()
    val releaseKeys = linkedSetOf<String>()
    val rows = HashMap<String, String>()
    val groups = LinkedHashMap<String, GroupRead>()
    // Their ranks without the holds.
    val ranks = placeInPriority(priorityRoots, metaMap, liftByThreadId).associate { (rank, thread) -> thread.id to rank }
    for (root in priorityRoots) {
        val meta = metaMap[root.id]
        noteReads(root, childrenByParentId, metaMap, groupCounts, groups, rows)
        val rank = ranks[root.id]
        val key = threadScopeKey(root)
        val canOperate = meta?.canOperate ?: true
        when (rank) {
            null -> releaseKeys += key
            2 -> if (canOperate) {
                if (isThreadUnread(root, meta) || isThreadWoke(meta)) markIds += root.id
                releaseKeys += key
            }
        }
        for (child in collectFoldedDescendants(root.id, childrenByParentId)) {
            val childMeta = metaMap[child.id]
            if ((childMeta?.canOperate ?: true) && isThreadUnread(child, childMeta)) {
                markIds += child.id
            }
        }
    }
    return PriorityReadPlan(ThreadReadPlan(shownSequences(markIds, metaMap), groups), releaseKeys.toList(), rows)
}

internal fun applyTrailingDividers(entries: List<ThreadListV2Entry>): List<ThreadListV2Entry> =
    entries.mapIndexed { index, entry ->
        val next = entries.getOrNull(index + 1)
        val divider = next is ThreadListV2Entry.ThreadRow ||
            (next is ThreadListV2Entry.PendingRow && !next.showPendingDivider)
        when (entry) {
            is ThreadListV2Entry.ThreadRow -> entry.copy(showTrailingDivider = divider)
            is ThreadListV2Entry.PendingRow -> entry.copy(showTrailingDivider = divider)
            else -> entry
        }
    }

internal fun threadScopeKey(thread: ThreadSummary): String = "${thread.environmentId}:${thread.id}"

internal fun extractFolderName(workspaceRoot: String?): String? =
    ThreadProjectLabel.folderLabel(workspaceRoot)

/** The order of the Threads shelf, which is desktop's. */
internal fun orderedForShelf(
    threads: List<ThreadSummary>, metaMap: Map<String, ThreadListItemMetadata>, order: RustThreadOrder,
): List<ThreadSummary> {
    val times = threads.map { RustOrderedThread(it.id, metaMap[it.id]?.createdAtEpochMs, it.cardUpdatedAtMs ?: it.updatedEpochMs.takeIf { at -> at > 0L }) }
    return DirectThreadListUniFfi.orderThreads(times, order).map(threads::get)
}

/**
 * How much of what the filters of [input] leave is on this phone. A thread without a project can still belong to one by its folder, so its group
 * counts for every project.
 */
internal fun fillScopeOf(input: ThreadListV2Input): MainListScope {
    if (!input.fill.isActive || input.isDisjointScope) return MainListScope()
    val projectKey = input.selectedProjectKey ?: return input.fill.scope(input.selectedMachineId)
    val keys = MainGroupProjects(input)
    return input.fill.scope(input.selectedMachineId) { group ->
        group.kind == RustMainGroupKind.OTHER || group.kind == RustMainGroupKind.PROJECT && keys.keyOf(group).let { it == null || it == projectKey }
    }
}

/** The project a group of the main list is shown under: by the project's own folder, or else by a thread of it. Null when neither is here. */
internal class MainGroupProjects(private val input: ThreadListV2Input) {
    private val projects = input.projectGrouping.projects.associateBy { it.environmentId to it.id }
    private val byThread: Map<Pair<String, String>, ThreadSummary> by lazy {
        input.threads.associateBy { it.environmentId to input.metadataByThreadId[it.id]?.groupKey.orEmpty() }
    }

    fun keyOf(group: MainGroup): String? = projects[group.machineId to group.projectId]?.let(input.projectGrouping::projectKey)
        ?: byThread[group.machineId to group.id.groupKey]?.let { input.projectGrouping.threadKey(it, input.metadataByThreadId[it.id]) }
}
