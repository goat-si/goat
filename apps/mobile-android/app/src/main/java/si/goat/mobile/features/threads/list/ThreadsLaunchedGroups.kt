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

/** The last line of the list. Null when no computer in view has ended jobs. */
internal fun pastJobsRow(input: ThreadListV2Input): ThreadListV2Entry.PastJobsRow? =
    input.launched.jobs.past.filter { input.showsJobsOf(it.environmentId) }.ifEmpty { null }?.let { ThreadListV2Entry.PastJobsRow(it) }

/** Jobs belong to a computer and to no project. */
internal fun ThreadListV2Input.showsJobsOf(environmentId: String): Boolean =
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
