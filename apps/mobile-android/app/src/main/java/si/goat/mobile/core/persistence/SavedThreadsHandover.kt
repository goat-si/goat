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

    /** Every computer that was paired since the app started. */
    private val paired = HashSet<String>()

    /** These saved threads are gone. */
    fun finish(threadIds: Set<String>) {
        saved?.keys?.removeAll(threadIds)
    }

    fun forget() { saved = LinkedHashMap() }

    fun merge(live: WorkspaceSnapshot, cached: WorkspaceSnapshot?, fill: MainListFill): WorkspaceSnapshot {
        val isConnected = live.connectionState is CoreConnectionState.Connected
        val isAway = live.connectionState !is CoreConnectionState.AuthExpired && live.connectionState !is CoreConnectionState.Unbound
        // It starts with the first connection, and a lost one does not end it.
        if (!isConnected && (saved == null || !isAway || live.hosts.isEmpty())) return live
        val awaited = awaited(live)
        val hasWholeLists = isConnected && !live.awaitsThreads && !fill.isActive
        if (hasWholeLists && awaited.isEmpty()) forget()
        val left = saved ?: LinkedHashMap<String, ThreadSummary>().also { all -> cached?.threads?.associateByTo(all) { it.id }; if (cached != null) saved = all }
        if (hasWholeLists) left.values.retainAll { mayStillCome(it, live, fill, awaited) }
        if (left.isEmpty()) return live
        // A thread that was here once and leaves is gone.
        live.threads.forEach { left.remove(it.id) }
        left.keys.removeAll(fill.goneThreadIds)
        // Only a paired computer can be unpaired. A linked machine is not among the hosts before its computer has named it.
        paired += live.hostAnswers.keys
        val unpaired = paired - live.hosts.mapTo(HashSet()) { it.id }
        if (live.hosts.isNotEmpty() && unpaired.isNotEmpty()) left.values.removeAll { it.environmentId in unpaired }
        if (left.isEmpty()) return live
        return live.copy(threads = live.threads + if (live.awaitsThreads || !isConnected) left.values else left.values.map { it.atRest() })
    }

    /** The saved threads that their machine would have sent by now. One that could not name all its groups may still have the others. */
    fun finished(live: WorkspaceSnapshot, fill: MainListFill): Set<String> {
        val left = saved.orEmpty()
        if (left.isEmpty() || live.awaitsThreads || live.connectionState !is CoreConnectionState.Connected) return emptySet()
        val awaited = awaited(live)
        val waits = fill.groups.filterNot { it.isRead }.mapTo(HashSet()) { it.machineId }
        return left.values.filter { thread ->
            val machine = thread.environmentId
            !mayStillCome(thread, live, fill, awaited) && machine !in waits && (machine !in fill.unknownMachineIds || machine in fill.topLevelMachineIds && thread.parentThreadId == null)
        }.mapTo(HashSet()) { it.id }
    }

    /** Paired computers that have not sent a list since the app started, such as one that is switched off. */
    private fun awaited(live: WorkspaceSnapshot): Set<String> = live.hosts.mapNotNullTo(HashSet()) { host -> host.id.takeIf { live.hostAnswers[it] == false } }

    /** Whether only an [awaited] computer can tell if this thread is gone: it is its own, or of a machine that no other one speaks for. */
    private fun mayStillCome(thread: ThreadSummary, live: WorkspaceSnapshot, fill: MainListFill, awaited: Set<String>): Boolean {
        val machine = thread.environmentId
        if (awaited.isEmpty() || machine in awaited) return awaited.isNotEmpty()
        val isNamed = machine in live.hostAnswers || machine in fill.completeMachineIds || live.hosts.any { it.isMachine(machine) }
        return !isNamed && live.threads.none { it.environmentId == machine }
    }
}
