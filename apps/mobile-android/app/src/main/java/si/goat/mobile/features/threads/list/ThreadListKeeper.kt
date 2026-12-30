package si.goat.mobile.features.threads.list

import si.goat.mobile.core.models.GoatCoreLog

/** Makes the lists and remembers the last good one, which stays on screen when the shared core fails (iOS ThreadListLayoutBuilder). */
internal class ThreadListKeeper(private val build: (ThreadListV2Input) -> ThreadListV2PartitionResult = ::buildThreadListV2Partition) {
    /** What the person chose to see. A list of another choice is no answer to this one. */
    private data class Scope(val machineId: String?, val projectKey: String?, val isSearch: Boolean, val isByProject: Boolean)

    private var lastGood: Pair<Scope, ThreadListV2PartitionResult>? = null

    fun list(input: ThreadListV2Input): ThreadListV2PartitionResult {
        val scope = Scope(input.selectedMachineId, input.selectedProjectKey, input.searchQuery.isNotBlank(), input.projectView != null)
        return try {
            build(input).also { lastGood = scope to it }
        } catch (_: ThreadListFailedException) {
            val kept = lastGood?.takeIf { it.first == scope }?.second
            GoatCoreLog.e("thread list: the core failed on ${input.threads.size} threads, " + if (kept == null) "and there is no earlier list to show" else "so the last good list stays")
            // The rows that Priority holds must outlive the failure.
            kept ?: emptyThreadListV2PartitionResult().copy(priorityRootKeys = input.priorityHolds)
        }
    }
}
