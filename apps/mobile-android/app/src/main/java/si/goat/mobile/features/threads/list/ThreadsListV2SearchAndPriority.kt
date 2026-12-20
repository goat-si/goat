package si.goat.mobile.features.threads.list

import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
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
        thread.id !in seen && isNeedsYouOrRunning(thread, metadataByThreadId[thread.id])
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
        thread.projectName.lowercase().contains(needle) ||
            thread.environmentName.lowercase().contains(needle) ||
            thread.lastMessagePreview.lowercase().contains(needle) -> 3
        else -> null
    }
}

internal fun resolveRawStatus(thread: ThreadSummary, meta: ThreadListItemMetadata?): ThreadListStatus {
    if (meta != null) return meta.status
    thread.threadStatus?.let { return it }
    return when {
        thread.needsAttention -> ThreadListStatus.APPROVAL
        thread.isRunning -> ThreadListStatus.WORKING
        else -> ThreadListStatus.READY
    }
}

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

internal fun isListable(thread: ThreadSummary, meta: ThreadListItemMetadata?, searching: Boolean): Boolean {
    if (thread.isArchived) return false
    if (meta == null) return true
    if (meta.isSubagent && !meta.isCodingBotWork) return false
    if (meta.isSideChat) return false
    if (!searching && meta.isHiddenBotObservation) return false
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

internal fun resolvePriorityRank(
    thread: ThreadSummary,
    meta: ThreadListItemMetadata?,
    lift: ThreadListV2LaunchLift?,
): Int? {
    val status = liftStatus(resolveRawStatus(thread, meta), lift)
    return when {
        status == ThreadListStatus.APPROVAL || status == ThreadListStatus.INPUT -> 0
        status == ThreadListStatus.WORKING || status == ThreadListStatus.WAITING -> 1
        status == ThreadListStatus.FAILED ||
            isThreadUnread(thread, meta) ||
            isThreadWoke(meta) ||
            lift == ThreadListV2LaunchLift.UNSEEN -> 2
        else -> null
    }
}

internal fun applyPriorityHold(
    rank: Int?,
    key: String,
    isSettled: Boolean,
    holds: Map<String, Boolean>,
    released: Boolean,
): Int? {
    if (released || rank != null || key !in holds) return rank
    return if (holds[key] == isSettled) 2 else null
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

internal fun formatLaunchGroupLabel(
    totalCount: Int,
    states: List<ThreadListV2LaunchChildState>,
    extraAttention: Int = 0,
    extraWorking: Int = 0,
): String {
    val parts = mutableListOf("$totalCount launched")
    val attention = maxOf(states.count { it == ThreadListV2LaunchChildState.ATTENTION }, extraAttention)
    val working = maxOf(states.count { it == ThreadListV2LaunchChildState.WORKING }, extraWorking)
    if (attention > 0) parts += "$attention needs you"
    if (working > 0) parts += "$working working"
    return parts.joinToString(" · ")
}

internal fun buildMarkAllReadPlan(
    priorityRoots: List<ThreadSummary>,
    childrenByParentId: Map<String, List<ThreadSummary>>,
    metaMap: Map<String, ThreadListItemMetadata>,
): PriorityReadPlan {
    val markIds = linkedSetOf<String>()
    val releaseKeys = linkedSetOf<String>()
    for (root in priorityRoots) {
        val meta = metaMap[root.id]
        val canOperate = meta?.canOperate ?: true
        if (canOperate && (isThreadUnread(root, meta) || isThreadWoke(meta))) {
            markIds += root.id
            releaseKeys += threadScopeKey(root)
        }
        for (child in childrenByParentId[root.id].orEmpty()) {
            val childMeta = metaMap[child.id]
            if ((childMeta?.canOperate ?: true) && isThreadUnread(child, childMeta)) {
                markIds += child.id
                releaseKeys += threadScopeKey(root)
            }
        }
    }
    return PriorityReadPlan(markIds.toList(), releaseKeys.toList())
}

internal fun buildClearReadPlan(
    priorityRoots: List<ThreadSummary>,
    childrenByParentId: Map<String, List<ThreadSummary>>,
    liftByThreadId: Map<String, ThreadListV2LaunchLift>,
    metaMap: Map<String, ThreadListItemMetadata>,
): PriorityReadPlan {
    val markIds = linkedSetOf<String>()
    val releaseKeys = linkedSetOf<String>()
    for (root in priorityRoots) {
        val meta = metaMap[root.id]
        val rank = resolvePriorityRank(root, meta, liftByThreadId[root.id])
        val key = threadScopeKey(root)
        val canOperate = meta?.canOperate ?: true
        when (rank) {
            null -> releaseKeys += key
            2 -> if (canOperate) {
                if (isThreadUnread(root, meta) || isThreadWoke(meta)) markIds += root.id
                releaseKeys += key
            }
        }
        for (child in childrenByParentId[root.id].orEmpty()) {
            val childMeta = metaMap[child.id]
            if ((childMeta?.canOperate ?: true) && isThreadUnread(child, childMeta)) {
                markIds += child.id
            }
        }
    }
    return PriorityReadPlan(markIds.toList(), releaseKeys.toList())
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

internal fun extractFolderName(workspaceRoot: String?): String? {
    val trimmed = workspaceRoot?.trim()?.trimEnd('/', '\\') ?: return null
    if (trimmed.isEmpty()) return null
    val slash = maxOf(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'))
    return if (slash >= 0) trimmed.substring(slash + 1).ifEmpty { null } else trimmed
}
