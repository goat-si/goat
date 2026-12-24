package si.goat.mobile.features.threads.list

import si.goat.mobile.core.ffi.DirectThreadGroupsUniFfi
import si.goat.mobile.core.ffi.RustGroupCounts
import si.goat.mobile.core.ffi.RustJobStatus
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.launched.ExternalJobItem
import si.goat.mobile.features.threads.launched.ListedThreads

/** What the computers count and run apart from the cards on this phone. */
internal data class LaunchedSlice(val groupCounts: Map<String, RustGroupCounts> = emptyMap(), val jobs: List<ExternalJobItem> = emptyList())

internal fun ThreadsHeavyProjection.listedThreads() =
    ListedThreads(partition.groups, workspace.threads.associateBy { it.id }, metadataByThreadId, workspace.hosts.size)

/** A coordinator with the threads it started, as its line and its sheet need them. */
data class LaunchedGroup(val coordinator: ThreadSummary, val counts: RustGroupCounts, val childIds: List<String>)

/**
 * Counts the threads of [thread]. The computer's own count goes first. Without one the count comes from the threads this phone holds and from
 * what the computer said it holds back. Null when there are none.
 */
internal fun launchedGroupOf(
    thread: ThreadSummary, children: List<ThreadSummary>, states: List<ThreadListV2LaunchChildState>, unfoldedCount: Int, input: ThreadListV2Input,
): LaunchedGroup? {
    val childIds = children.map { it.id }
    input.groupCounts[thread.id]?.let { return LaunchedGroup(thread, it, childIds) }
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

/** The Priority rows with the active jobs among them, by urgency and then by time. Threads and jobs each keep their own order. */
internal fun withJobs(
    threads: List<Pair<Int, ThreadSummary>>, input: ThreadListV2Input, metaMap: Map<String, ThreadListItemMetadata>,
): List<Pair<ThreadSummary?, ThreadListV2Entry.JobRow?>> {
    val jobs = if (input.selectedProjectKey != null) emptyList() else input.jobs.filter { input.selectedMachineId == null || it.environmentId == input.selectedMachineId }
    val rows = ArrayList<Pair<ThreadSummary?, ThreadListV2Entry.JobRow?>>(threads.size + jobs.size)
    var next = 0
    for (item in jobs) {
        val rank = when (item.job.status) {
            RustJobStatus.NEEDS_YOU -> 0
            RustJobStatus.RUNNING -> 1
            RustJobStatus.FAILED, RustJobStatus.DONE -> 2
        }
        val at = LiveGoatCoreClientProjections.parseRfc3339Ms(item.job.updatedAt) ?: 0L
        while (next < threads.size && threads[next].let { (own, thread) -> own < rank || (own == rank && resolvePromptTimestampMs(thread, metaMap[thread.id]) >= at) }) {
            rows += threads[next++].second to null
        }
        rows += null to ThreadListV2Entry.JobRow(item, DirectThreadGroupsUniFfi.groupSummary(true, item.job.counts))
    }
    while (next < threads.size) rows += threads[next++].second to null
    return rows
}
