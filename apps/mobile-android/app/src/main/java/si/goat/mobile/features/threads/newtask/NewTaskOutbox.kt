package si.goat.mobile.features.threads.newtask

import android.content.Context
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.core.auth.NewTaskContextWireRecord
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.features.threads.detail.DurableAttachmentCopies
import si.goat.mobile.features.threads.detail.withLocalCopy

/**
 * A draft whose first message waits for its machine. The draft's request id is the host's idempotency key, so
 * every retry is the same start and a lost answer cannot create a second thread.
 */
data class NewTaskQueuedStart(
    val queuedAtMs: Long,
    /** The model picked when the message was queued; the outbox never swaps it for another one. */
    val modelId: String,
    val failedUploads: Int = 0,
    val contextRecords: List<NewTaskContextWireRecord> = emptyList(),
)

/** What one delivery attempt left to do. */
internal enum class QueuedDelivery { FINISHED, RETRY }

/** Failed attachment uploads before the message goes back to its draft (RN MAX_QUEUED_UPLOAD_ATTEMPTS). */
internal const val MAX_QUEUED_UPLOAD_ATTEMPTS = 5

private val RETRY_DELAYS_MS = longArrayOf(2_000L, 5_000L, 15_000L, 30_000L, 60_000L)

/**
 * Starts queued drafts when their machine is connected (RN threadOutboxDelivery.ts). It runs while the app does and
 * resumes from the saved drafts after a restart. A draft open on screen belongs to the person and is left alone.
 */
internal class NewTaskOutbox(
    private val coreClient: GoatCoreClient,
    private val store: NewTaskFlowStore,
    private val controller: NewTaskDraftController,
    private val scope: CoroutineScope,
) {
    private data class Waiting(val queued: Set<String> = emptySet(), val ready: Set<String> = emptySet())

    private val waiting = MutableStateFlow(Waiting())
    private val deliveries = HashMap<String, Job>()

    fun start() {
        scope.launch {
            combine(store.all, coreClient.newTaskCatalog, store.activeRequest) { drafts, catalog, active ->
                val queued = drafts.values.filter { it.queued != null }
                Waiting(
                    queued = queued.mapTo(HashSet()) { it.requestId },
                    ready = queued.filter { it.requestId != active && canDeliver(it, catalog) }.mapTo(HashSet()) { it.requestId },
                )
            }.collect { next ->
                waiting.value = next
                for (requestId in next.queued) {
                    if (deliveries[requestId]?.isActive != true) deliveries[requestId] = scope.launch { deliver(requestId) }
                }
                deliveries.entries.removeAll { it.key !in next.queued && !it.value.isActive }
            }
        }
    }

    private fun canDeliver(draft: NewTaskDraftState, catalog: NewTaskCatalog): Boolean {
        val environment = catalog.environment(draft.project?.environmentId ?: return false) ?: return false
        return environment.fleet == null && environment.phase == NewTaskConnectionPhase.CONNECTED &&
            environment.canOperate && resolveDraftProject(catalog, draft.project) != null
    }

    private suspend fun deliver(requestId: String) {
        var failures = 0
        while (true) {
            val state = waiting.first { requestId in it.ready || requestId !in it.queued }
            if (requestId !in state.queued) return
            if (controller.deliverQueued(requestId) == QueuedDelivery.FINISHED) return
            // A machine that goes away and returns is tried at once; otherwise the wait grows.
            val pause = RETRY_DELAYS_MS[failures.coerceAtMost(RETRY_DELAYS_MS.lastIndex)]
            val left = withTimeoutOrNull(pause) { waiting.first { requestId !in it.ready } }
            failures = if (left == null) failures + 1 else 0
        }
    }
}

/** Gives every draft attachment its own file, so a waiting draft still has it after the picker's permission ends. */
internal class NewTaskAttachmentCopies(
    private val context: Context,
    private val store: NewTaskFlowStore,
    private val scope: CoroutineScope,
) {
    private val requested = HashSet<String>()

    fun start() {
        scope.launch {
            store.all.collect { drafts ->
                for (draft in drafts.values) {
                    for (attachment in draft.attachments) {
                        val uri = attachment.uriString?.takeIf { it.startsWith("content:", ignoreCase = true) } ?: continue
                        if (requested.add(draft.requestId + "|" + attachment.id + "|" + uri)) copy(draft.requestId, uri, attachment.name)
                    }
                }
            }
        }
    }

    private fun copy(requestId: String, uri: String, name: String) = scope.launch {
        val local = DurableAttachmentCopies.obtain(context, uri, name) ?: return@launch
        if (requestId !in store.all.value) return@launch
        store.update(requestId) { draft -> draft.copy(attachments = draft.attachments.map { it.withLocalCopy(uri, local) }) }
    }
}
