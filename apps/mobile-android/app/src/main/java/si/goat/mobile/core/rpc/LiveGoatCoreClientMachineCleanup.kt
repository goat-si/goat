package si.goat.mobile.core.rpc

import android.app.Application
import si.goat.mobile.core.ffi.DirectThreadBaselineCacheUniFfi
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskRuntime

/**
 * Removes what this phone kept for a computer that was removed (RN connection/environment-owned-data-cleanup.ts): messages
 * and answers that wait, new tasks that wait, unsent drafts and saved threads. Otherwise a message from before would be sent
 * when the same computer is paired again. One part that fails does not keep the others.
 */
internal class LiveGoatCoreClientMachineCleanup(
    private val runtime: LiveGoatCoreClientRuntime,
    private val application: () -> Application?,
    private val drafts: () -> ThreadDraftStore = { ThreadDraftStore.forProcess() },
    private val newTasks: () -> NewTaskFlowStore? = { application()?.let { NewTaskRuntime.of(it).store } },
) {
    fun clear(environmentId: String) {
        if (environmentId.isBlank()) return
        step("outbox") { clearOutbox(environmentId) }
        step("drafts") { clearDrafts(environmentId) }
        step("new tasks") { clearNewTasks(environmentId) }
        step("threads") { clearThreads(environmentId) }
        step("saved threads") { clearSavedThreads(environmentId) }
        step("snapshots") { runtime.refreshOutboxSnapshots() }
    }

    private fun clearOutbox(environmentId: String) {
        val bridge = runtime.bridge
        if (cancelAll(environmentId)) return
        // An entry on its way cannot be cancelled. No connection is left that could answer it, so it is taken back first.
        val generation = runtime.monotonicOutboxGeneration(environmentId, 0L) + 1L
        bridge.onOutboxSocketReconnected(environmentId, runtime.monotonicOutboxGeneration(environmentId, generation), runtime.clockMs())
        if (!cancelAll(environmentId)) GoatCoreLog.w("Saved messages of a removed computer are left env=$environmentId")
    }

    /** True when nothing is left. */
    private fun cancelAll(environmentId: String): Boolean =
        runtime.bridge.listOutboxEntries(environmentId).filterNot { runtime.bridge.cancelOutboxEntry(it.entryId, runtime.clockMs()) }.isEmpty()

    private fun clearDrafts(environmentId: String) {
        val saved = ThreadDraftStore.defaultPersistence?.loadAll()?.keys.orEmpty()
        val store = drafts()
        for (threadKey in saved) {
            if (HostScopedThreadId.parse(threadKey).environmentId != environmentId) continue
            store.mutate(threadKey) { it.copy(draftText = "", attachments = emptyList(), draftRevision = it.draftRevision + 1L) }
        }
    }

    private fun clearNewTasks(environmentId: String) {
        val store = newTasks() ?: return
        store.all.value.values.filter { it.project?.environmentId == environmentId }.forEach { store.remove(it.requestId) }
    }

    private fun clearThreads(environmentId: String) {
        for ((scopedId, flow) in runtime.threadFlows.entries.toList()) {
            if (HostScopedThreadId.parse(scopedId).environmentId != environmentId) continue
            runtime.streamingDeltaFlows.remove(scopedId)
            runtime.latestSeqByThread.remove(scopedId)
            runtime.oldestLoadedSeqByThread.remove(scopedId)
            runtime.outboxSync.evictThread(scopedId)
            runtime.frames.evictThread(scopedId)
            // A screen that still shows the thread keeps its flow and goes empty.
            if (flow.subscriptionCount.value > 0) flow.value = runtime.defaultThreadSnapshot(scopedId)
            else {
                runtime.threadFlows.remove(scopedId, flow)
                synchronized(runtime.threadFlowLruLock) { runtime.threadFlowLru.remove(scopedId) }
            }
        }
    }

    private fun clearSavedThreads(environmentId: String) {
        val cache = DirectThreadBaselineCacheUniFfi.open(runtime.bridge) ?: return
        // Also after an error: a Hub's cursor covers the computers behind it and would skip the cards that are gone.
        try { cache.clear(environmentId) } finally { runtime.cardRestart.afterCacheClear() }
    }

    private inline fun step(name: String, clear: () -> Unit) {
        runCatching(clear).onFailure { GoatCoreLog.w("Could not clear $name of a removed computer", it) }
    }
}
