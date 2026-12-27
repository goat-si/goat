package si.goat.mobile.core.rpc

import android.app.Application
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.copyWhileShared
import si.goat.mobile.core.ffi.DirectThreadBaselineCacheUniFfi
import si.goat.mobile.core.ffi.NativeOutboxEntryRecord
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.files.FileEditDrafts
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskRuntime

/**
 * Removes what this phone kept for a computer that was removed (RN connection/environment-owned-data-cleanup.ts): messages
 * and answers that wait, new tasks that wait, unsent drafts, unsaved file text and saved threads. Otherwise a message from before would be sent
 * when the same computer is paired again. A Hub also carries messages for the computers behind it: those go with the
 * computer they are for, or take another way when the Hub is removed. One part that fails does not keep the others.
 */
internal class LiveGoatCoreClientMachineCleanup(
    private val runtime: LiveGoatCoreClientRuntime,
    private val application: () -> Application?,
    private val drafts: () -> ThreadDraftStore = { ThreadDraftStore.forProcess() },
    private val newTasks: () -> NewTaskFlowStore? = { application()?.let { NewTaskRuntime.of(it).store } },
) {
    /** [nodeIds] are the environments by node id from before the computer was removed. */
    fun clear(environmentId: String, nodeIds: Map<String, String>) {
        if (environmentId.isBlank()) return
        step("outbox") { clearOutbox(environmentId, nodeIds) }
        step("drafts") { clearDrafts(environmentId) }
        step("file edits") {
            application()?.let(FileEditDrafts::attach) // Nobody may have opened Files since the app started.
            FileEditDrafts.forgetMachine(environmentId, nodeIds)
        }
        step("new tasks") { clearNewTasks(environmentId) }
        step("threads") { clearThreads(environmentId) }
        step("saved threads") { clearSavedThreads(environmentId) }
        step("snapshots") { runtime.refreshOutboxSnapshots() }
    }

    private fun clearOutbox(environmentId: String, nodeIds: Map<String, String>) {
        val bridge = runtime.bridge
        if (bridge.listOutboxEntries(environmentId).any { it.status == OutboxStatus.SENDING }) {
            // An entry on its way cannot be cancelled. No connection is left that could answer it, so it is taken back first.
            val generation = runtime.monotonicOutboxGeneration(environmentId, 0L) + 1L
            bridge.onOutboxSocketReconnected(environmentId, runtime.monotonicOutboxGeneration(environmentId, generation), runtime.clockMs())
            runtime.outboxSync.uploads.requeueUnsent(environmentId)
        }
        var left = 0
        val moved = LinkedHashSet<String>()
        for (entry in bridge.listOutboxEntries(null)) {
            val owner = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(machineNodeId(entry), nodeIds) ?: entry.environmentId
            if (owner != environmentId && entry.environmentId != environmentId) continue
            val route = if (owner == environmentId) null else runtime.resolveRouteTarget(owner)?.takeIf { it.transportEnvironmentId != environmentId }
            if (route == null) {
                if (!bridge.cancelOutboxEntry(entry.entryId, runtime.clockMs())) left += 1
            } else if (entry.status != OutboxStatus.QUEUED || entry.lastError != null || entry.clientRequestId in runtime.outboxSync.triedRequestIds) {
                // It was tried and may have arrived. With a new id its computer would take it twice, so it stays in its thread.
            } else if (move(entry, HostScopedThreadId.format(owner, entry.threadId), route)) {
                moved += route.transportEnvironmentId
            } else {
                left += 1
            }
        }
        if (left > 0) GoatCoreLog.w("$left saved messages of a removed computer are left env=$environmentId")
        moved.forEach(::deliver)
    }

    private fun machineNodeId(entry: NativeOutboxEntryRecord): String? {
        val payload = runCatching { JSONObject(entry.payloadJson) }.getOrNull() ?: return null
        return (payload.optJSONObject("params") ?: payload).optJSONObject("machine")?.optNonNullString("nodeId")
    }

    /**
     * Saves a message that was never sent for the way that is left to its computer, then removes the old one. It gets new
     * ids, because the outbox holds the old one until then.
     */
    private fun move(entry: NativeOutboxEntryRecord, scopedThreadId: String, route: LiveGoatCoreClientRuntime.ResolvedRouteTarget): Boolean {
        val bridge = runtime.bridge
        val payload = JSONObject(entry.payloadJson)
        for (part in listOfNotNull(payload.optJSONObject("params") ?: payload, payload.optJSONObject("changeThread"))) {
            val machine = route.remoteMachine
            if (machine == null) part.remove("machine") else part.put("machine", JSONObject().put("nodeId", machine.first).put("name", machine.second))
        }
        val entryId = "outbox-${UUID.randomUUID()}"
        val saved = bridge.enqueueOutboxMessage(
            entryId, "crq-${UUID.randomUUID()}", route.transportEnvironmentId, entry.threadId, payload.toString(), runtime.clockMs(), entry.kind,
        )
        if (!saved) return false
        if (!bridge.cancelOutboxEntry(entry.entryId, runtime.clockMs())) {
            bridge.cancelOutboxEntry(entryId, runtime.clockMs())
            return false
        }
        val notices = runtime.outboxSync.notices
        if (entry.entryId in notices.waiting.value) notices.queued(bridge, entryId, scopedThreadId)
        return true
    }

    private fun deliver(environmentId: String) {
        val attached = runtime.resolveAttachedSocket(environmentId) ?: return
        runtime.scope.launch {
            try {
                runtime.dispatchReadyOutbox(attached, null, null)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                GoatCoreLog.w("A saved message was not sent yet env=$environmentId", failure)
            }
        }
    }

    private fun clearDrafts(environmentId: String) {
        val saved = ThreadDraftStore.defaultPersistence?.loadAll()?.keys.orEmpty()
        val store = drafts()
        for (threadKey in saved) {
            if (HostScopedThreadId.parse(threadKey).environmentId != environmentId) continue
            store.mutate(threadKey) { it.copy(draftText = "", attachments = emptyList(), quote = null, draftRevision = it.draftRevision + 1L) }
        }
    }

    private fun clearNewTasks(environmentId: String) {
        val store = newTasks() ?: return
        store.all.value.values.filter { it.project?.environmentId == environmentId }.forEach { store.remove(it.requestId) }
    }

    private fun clearThreads(environmentId: String) {
        for ((scopedId, flow) in runtime.threadFlows.entries.copyWhileShared()) {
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
