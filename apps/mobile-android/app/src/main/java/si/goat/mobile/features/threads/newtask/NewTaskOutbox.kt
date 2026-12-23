package si.goat.mobile.features.threads.newtask

import android.app.Application
import android.net.Uri
import java.util.concurrent.ConcurrentHashMap
import kotlin.coroutines.AbstractCoroutineContextElement
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import android.content.Context
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.features.library.projects.IncomingShareIntentInbox
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.detail.DurableAttachmentCopies
import si.goat.mobile.features.threads.detail.withLocalCopy

/** A draft whose first message waits for its machine. */
data class NewTaskQueuedStart(
    val queuedAtMs: Long,
    /** The model picked when the message was queued; the outbox never swaps it for another one. */
    val modelId: String,
    val failedUploads: Int = 0,
)

/**
 * A start that went out and whose answer has not arrived: the thread may exist. [params] is the request as sent; it is
 * repeated word for word, because the host answers a changed request under the same key with a conflict. Null after an edit.
 */
data class NewTaskSentStart(val atMs: Long, val params: String?) {
    /** The host remembers a start for 30 minutes (dedupe_cache.rs START_OUTCOME_TTL); later a repeat is a second thread. */
    fun isRepeatable(nowMs: Long): Boolean = nowMs - atMs in 0L..REPEAT_WINDOW_MS

    private companion object {
        const val REPEAT_WINDOW_MS = 25L * 60L * 1000L
    }
}

/** Travels with a start through the client wrappers: the request to repeat, and where to save a new one before it is sent. */
internal class NewTaskStartJournal(val saved: String?, val onSend: suspend (String) -> Unit) : AbstractCoroutineContextElement(NewTaskStartJournal) {
    companion object Key : CoroutineContext.Key<NewTaskStartJournal>
}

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

    fun start(): Job = scope.launch {
        combine(store.all, coreClient.newTaskCatalog, store.openDrafts) { drafts, catalog, open ->
            val queued = drafts.values.filter { it.queued != null }
            Waiting(
                queued = queued.mapTo(HashSet()) { it.requestId },
                ready = queued.filter { it.requestId !in open && canDeliver(it, catalog) }.mapTo(HashSet()) { it.requestId },
            )
        }.collect { next ->
            waiting.value = next
            for (requestId in next.queued) {
                if (deliveries[requestId]?.isActive != true) deliveries[requestId] = launch { deliver(requestId) }
            }
            deliveries.entries.removeAll { it.key !in next.queued && !it.value.isActive }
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

/** Gives every draft attachment its own file, and removes that file once no draft uses it. */
internal class NewTaskAttachmentCopies(
    private val context: Context,
    private val store: NewTaskFlowStore,
    private val scope: CoroutineScope,
) {
    private val copying = HashMap<String, Job>()

    /** Copies made by this process. A draft may go before [start] sees the state that names its file. */
    private val made: MutableSet<String> = ConcurrentHashMap.newKeySet()

    fun start() {
        IncomingShareIntentInbox.restore(context)
        val shared = IncomingShareIntentInbox.pending().flatMapTo(HashSet()) { it.copiedFiles() }
        DurableAttachmentCopies.sweepDraftCopies(context, fileUris(store.all.value.values) + shared)
        scope.launch {
            var used = emptySet<String>()
            store.all.collect { drafts ->
                // The copies are read first. A draft that names one was changed before it was added, so none in use is removed.
                val known = used + made
                val now = fileUris(store.all.value.values)
                val gone = known - now
                DurableAttachmentCopies.removeDraftCopies(context, gone)
                made -= gone
                used = now
                for (draft in drafts.values) {
                    for (attachment in draft.attachments) {
                        val uri = attachment.borrowedUri ?: continue
                        val key = copyKey(draft.requestId, attachment)
                        if (key !in copying) copying[key] = copy(draft.requestId, uri, attachment.name)
                    }
                }
            }
        }
    }

    /**
     * Returns once every file of the draft is this app's own, or names the first one that cannot be read. The address
     * another app lent ends with this process, and a queued message may be sent by a later one.
     */
    suspend fun keepAll(requestId: String): String? {
        for (attachment in store.get(requestId).attachments) {
            val uri = attachment.borrowedUri ?: continue
            copying[copyKey(requestId, attachment)]?.join()
            fun isBorrowed() = store.get(requestId).attachments.any { it.id == attachment.id && it.uriString == uri }
            if (isBorrowed()) copy(requestId, uri, attachment.name).join()
            if (isBorrowed()) return attachment.name
        }
        return null
    }

    private val ComposerAttachment.borrowedUri: String? get() = uriString?.takeIf { it.startsWith("content:", ignoreCase = true) }

    private fun copyKey(requestId: String, attachment: ComposerAttachment) = requestId + "|" + attachment.id + "|" + attachment.uriString

    private fun fileUris(drafts: Collection<NewTaskDraftState>): Set<String> =
        drafts.flatMapTo(HashSet()) { draft -> draft.attachments.mapNotNull { it.uriString?.takeIf { uri -> uri.startsWith("file:") } } }

    private fun copy(requestId: String, uri: String, name: String) = scope.launch {
        val local = DurableAttachmentCopies.obtain(context, uri, name) ?: return@launch
        store.updateExisting(requestId) { draft -> draft.copy(attachments = draft.attachments.map { it.withLocalCopy(uri, local) }) }
        // The draft or the attachment may be gone by now.
        val copied = Uri.fromFile(local).toString()
        made += copied
        if (copied !in fileUris(store.all.value.values)) DurableAttachmentCopies.removeDraftCopies(context, setOf(copied))
    }
}

/**
 * The app's drafts and their outbox. There is one per process: a share can open a second activity, and two outboxes
 * over the same saved drafts would send one that is open in the other.
 */
internal class NewTaskRuntime(context: Context, private val scope: CoroutineScope) {
    init {
        NewTaskLocalPrefs.attach(context)
    }

    /** Drafts are saved in app-private preferences and restored on the next launch (review finding 2). */
    val store = NewTaskFlowStore(
        SharedPreferencesNewTaskDraftPersistence(context.getSharedPreferences(DRAFTS_FILE, Context.MODE_PRIVATE)),
    )
    private val controllers = HashMap<GoatCoreClient, NewTaskDraftController>()
    private var outboxClient: GoatCoreClient? = null
    private var outbox: Job? = null

    private val copies = NewTaskAttachmentCopies(context, store, scope).apply { start() }

    /** The controller of [coreClient], whose machines the outbox now delivers to. */
    fun controller(coreClient: GoatCoreClient): NewTaskDraftController {
        val controller = controllers.getOrPut(coreClient) { NewTaskDraftController(coreClient, store, scope, keepFiles = copies::keepAll) }
        if (outboxClient !== coreClient) {
            outbox?.cancel()
            outboxClient = coreClient
            outbox = NewTaskOutbox(coreClient, store, controller, scope).start()
        }
        return controller
    }

    companion object {
        private const val DRAFTS_FILE = "goat_new_task_drafts"
        private var current: Pair<Application, NewTaskRuntime>? = null
        private var currentScope: CoroutineScope? = null

        @Synchronized
        fun of(application: Application): NewTaskRuntime {
            current?.takeIf { it.first === application }?.let { return it.second }
            currentScope?.cancel()
            val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
            return NewTaskRuntime(application, scope).also {
                current = application to it
                currentScope = scope
            }
        }
    }
}
