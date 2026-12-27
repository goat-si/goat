package si.goat.mobile.core.persistence

import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.atRest
import si.goat.mobile.features.threads.list.MainListFill

/**
 * The saved threads after the first connection. They stay in the list until the computers have sent theirs, so that it does not shrink to the
 * active threads and grow again. A computer that counts its groups is read first, any other one only has to answer. Not safe for more than one
 * thread at a time.
 */
internal class SavedThreadsHandover {
    private var saved: LinkedHashMap<String, ThreadSummary>? = null

    /** The machines that sent all their threads. What is still saved of them is gone. */
    fun finish(machineIds: Set<String>) {
        saved?.values?.removeAll { it.environmentId in machineIds }
    }

    fun forget() { saved = LinkedHashMap() }

    fun merge(live: WorkspaceSnapshot, cached: WorkspaceSnapshot?, fill: MainListFill): WorkspaceSnapshot {
        if (live.connectionState !is CoreConnectionState.Connected) return live
        if (!live.awaitsThreads && !fill.isActive) forget()
        val left = saved ?: LinkedHashMap<String, ThreadSummary>().also { all -> cached?.threads?.associateByTo(all) { it.id }; if (cached != null) saved = all }
        if (left.isEmpty()) return live
        // A thread that was here once and leaves is gone.
        live.threads.forEach { left.remove(it.id) }
        if (left.isEmpty()) return live
        return live.copy(threads = live.threads + if (live.awaitsThreads) left.values else left.values.map { it.atRest() })
    }

    /** The machines of the saved threads that have nothing more to send. */
    fun finished(live: WorkspaceSnapshot, fill: MainListFill): Set<String> {
        val left = saved.orEmpty()
        if (left.isEmpty() || live.awaitsThreads || live.connectionState !is CoreConnectionState.Connected) return emptySet()
        val waits = fill.groups.filterNot { it.isRead }.mapTo(HashSet()) { it.machineId }
        return left.values.mapTo(HashSet()) { it.environmentId } - waits
    }
}
