package si.goat.mobile.features.threads.list

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.flow.flowOf
import si.goat.mobile.core.ffi.DirectThreadGroupsUniFfi
import si.goat.mobile.core.ffi.RustGroupCounts
import si.goat.mobile.core.ffi.RustJobStatus
import si.goat.mobile.core.ffi.RustJobThreadPlace
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.launched.CoordinatorCounts
import si.goat.mobile.features.threads.launched.CountedGroup
import si.goat.mobile.features.threads.launched.ExternalJobItem
import si.goat.mobile.features.threads.launched.ExternalJobLists
import si.goat.mobile.features.threads.launched.LaunchedThreadsClient
import si.goat.mobile.features.threads.launched.ListedThreads

/** What the computers count and run apart from the cards on this phone. */
data class LaunchedSlice(
    /** The hosts' own counts by coordinator. A coordinator that is missing is counted on this phone. */
    val groupCounts: Map<String, CoordinatorCounts> = emptyMap(),
    val jobs: ExternalJobLists = ExternalJobLists(),
    /** Threads on screen that keep the row they have. */
    val openRows: Set<String> = emptySet(),
    /** Every thread on screen. */
    val onScreen: Set<String> = openRows,
    /** Projects with unread threads, also threads this phone does not hold. */
    val unreadProjects: List<CountedGroup> = emptyList(),
) {
    /** A thread on screen keeps its row in the list, and does not get one because it is open. */
    internal fun keepingRowsOf(list: ThreadListV2PartitionResult): LaunchedSlice =
        if (openRows.isEmpty()) this else copy(openRows = list.visibleThreads.mapNotNullTo(HashSet()) { thread -> thread.id.takeIf { it in openRows } })
}

@OptIn(ExperimentalCoroutinesApi::class)
internal fun Flow<LaunchedThreadsClient?>.launchedSlices(): Flow<LaunchedSlice> = flatMapLatest { client ->
    if (client == null) flowOf(LaunchedSlice()) else combine(
        client.groupCounts, client.externalJobs, client.threadsOnScreen, client.unreadProjects,
    ) { counts, jobs, open, projects -> LaunchedSlice(counts, jobs, open, unreadProjects = projects) }
}.distinctUntilChanged()

internal fun ThreadsHeavyProjection.listedThreads(): ListedThreads {
    val online = buildSet {
        for (h in workspace.hosts) if (h.isOnline) { add(h.id); addAll(h.nodeIds) }
    }
    val offline = buildSet {
        for (h in workspace.hosts) if (!h.isOnline) {
            if (h.id !in online) add(h.id)
            for (n in h.nodeIds) if (n !in online) add(n)
        }
    }
    return ListedThreads(
        partition.groups,
        workspace.threads.associateBy { it.id },
        metadataByThreadId,
        workspace.hosts.size,
        onlineHostIds = online,
        offlineHostIds = offline,
        hasHostCatalog = true,
    )
}

/** A coordinator with the threads it started, as its line and its sheet need them. */
data class LaunchedGroup(
    val coordinator: ThreadSummary,
    val counts: RustGroupCounts,
    val childIds: List<String>,
    /** What the computers counted for [counts]. Empty when this phone counted. */
    val counted: List<CountedGroup> = emptyList(),
)

/**
 * Counts the threads of [thread]. The computer's own count goes first. Without one the count comes from the threads this phone holds and from
 * what the computer said it holds back. Null when there are none.
 */
internal fun launchedGroupOf(
    thread: ThreadSummary, children: List<ThreadSummary>, states: List<ThreadListV2LaunchChildState>, unfoldedCount: Int, input: ThreadListV2Input,
): LaunchedGroup? {
    val childIds = children.map { it.id }
    input.launched.groupCounts[thread.id]?.let { return LaunchedGroup(thread, it.counts, childIds, it.groups) }
    val unsent = maxOf(input.metadataByThreadId[thread.id]?.launchUnsentCount ?: 0, input.launchPages.unsentFor(thread) ?: 0)
    val total = resolveLauncherChildCounts(
        loadedCount = children.size,
        sqliteTotal = children.size,
        unsent = unsent,
        hostTotal = input.launchPages.totalFor(thread) ?: thread.childrenTotal.takeIf { it > 0 },
        hostCrossMachine = input.launchPages.crossMachineFor(thread),
        unfoldedCount = unfoldedCount,
        sameMachineLoadedCount = children.count { it.environmentId == thread.environmentId },
    ).totalCount
    if (total <= 0) return null
    val needsYou = minOf(total, maxOf(states.count { it == ThreadListV2LaunchChildState.ATTENTION }, thread.childrenNeedsYou))
    val running = minOf(total - needsYou, maxOf(states.count { it == ThreadListV2LaunchChildState.WORKING }, thread.childrenRunning))
    // These computers never hold back an unread thread.
    val unread = children.count { isThreadUnread(it, input.metadataByThreadId[it.id]) }
    return LaunchedGroup(thread, RustGroupCounts(total.toLong(), running.toLong(), needsYou.toLong(), unread.toLong()), childIds)
}

/**
 * The rows without the threads of external jobs, which stand behind their job. Where the job has no row, as in a project, they keep theirs. What such a thread started itself, and is not of a job, gets
 * its own row, because the row it was folded under is gone.
 */
internal fun withoutJobThreads(
    rows: List<ThreadSummary>, childrenByParentId: Map<String, List<ThreadSummary>>, input: ThreadListV2Input,
): List<ThreadSummary> {
    fun hasOwnRow(thread: ThreadSummary): Boolean {
        val job = thread.externalJob ?: return true
        if (thread.id in input.launched.openRows || !input.showsJobsOf(job.environmentId)) return true
        val isQuiet = childState(thread, input.metadataByThreadId[thread.id]) == ThreadListV2LaunchChildState.FINISHED
        return input.launched.jobs.placeOf(job, isQuiet, thread.isPinned) == RustJobThreadPlace.OWN_ROW
    }
    fun rowsOf(thread: ThreadSummary): List<ThreadSummary> =
        if (hasOwnRow(thread)) listOf(thread) else childrenByParentId[thread.id].orEmpty().flatMap(::rowsOf)
    return rows.flatMap(::rowsOf)
}

/** The last line of the list. Null when no computer in view has ended jobs. */
internal fun pastJobsRow(input: ThreadListV2Input): ThreadListV2Entry.PastJobsRow? =
    input.launched.jobs.past.filter { input.showsJobsOf(it.environmentId) }.ifEmpty { null }?.let { ThreadListV2Entry.PastJobsRow(it) }

/** Jobs belong to a computer and to no project. */
private fun ThreadListV2Input.showsJobsOf(environmentId: String): Boolean =
    selectedProjectKey == null && !isDisjointScope && (selectedMachineId == null || environmentId == selectedMachineId)

/** The Priority rows with the active jobs among them, by urgency and then by time. Threads and jobs each keep their own order. */
internal fun withJobs(
    threads: List<Pair<Int, ThreadSummary>>, input: ThreadListV2Input, metaMap: Map<String, ThreadListItemMetadata>,
): List<Pair<ThreadSummary?, ThreadListV2Entry.JobRow?>> {
    fun rankOf(item: ExternalJobItem) = when (item.job.status) {
        RustJobStatus.NEEDS_YOU -> 0
        RustJobStatus.RUNNING -> 1
        RustJobStatus.FAILED, RustJobStatus.DONE -> 2
    }
    fun timeOf(item: ExternalJobItem) = LiveGoatCoreClientProjections.parseRfc3339Ms(item.job.updatedAt) ?: 0L
    // Each computer orders only its own jobs.
    val jobs = input.launched.jobs.active.filter { input.showsJobsOf(it.environmentId) }.sortedWith(compareBy(::rankOf).thenByDescending(::timeOf))
    val rows = ArrayList<Pair<ThreadSummary?, ThreadListV2Entry.JobRow?>>(threads.size + jobs.size)
    var next = 0
    for (item in jobs) {
        val rank = rankOf(item)
        val at = timeOf(item)
        while (next < threads.size && threads[next].let { (own, thread) -> own < rank || (own == rank && resolvePromptTimestampMs(thread, metaMap[thread.id]) >= at) }) {
            rows += threads[next++].second to null
        }
        rows += null to ThreadListV2Entry.JobRow(item, DirectThreadGroupsUniFfi.groupSummary(true, item.job.counts))
    }
    while (next < threads.size) rows += threads[next++].second to null
    return rows
}
