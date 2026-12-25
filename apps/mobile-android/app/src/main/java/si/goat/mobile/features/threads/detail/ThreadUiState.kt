package si.goat.mobile.features.threads.detail

import android.content.Context
import android.content.SharedPreferences
import java.util.concurrent.atomic.AtomicLong
import kotlin.coroutines.AbstractCoroutineContextElement
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.ComposerPromptSuggestion
import si.goat.mobile.features.richcontent.markdown.RichBlock
import si.goat.mobile.features.richcontent.markdown.parseRichBlocks
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ComposerSuggestion
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.agents.ComposerTriggerDetector
import si.goat.mobile.features.threads.agents.ComposerTriggerKind
import si.goat.mobile.features.threads.agents.SubagentPillSegment

sealed interface MarkdownBlock {
    data class Heading(val text: String, val level: Int = 2) : MarkdownBlock
    data class Bullet(val text: String) : MarkdownBlock
    data class CodeBlock(val language: String?, val code: String) : MarkdownBlock
    data class Paragraph(val text: String) : MarkdownBlock
}

sealed interface ThreadFeedLoadState {
    data object Loading : ThreadFeedLoadState
    data object Ready : ThreadFeedLoadState
    data class Error(val message: String) : ThreadFeedLoadState
}

internal data class ThreadActionReservation(
    val actionId: String,
    val token: Long,
)

data class ActiveTriggerQuery(
    val trigger: SuggestionTrigger,
    val startIndex: Int,
    val query: String,
    val endIndex: Int = startIndex + 1 + query.length,
)

/**
 * Explicit mid-run input dispatch mode mapping directly to Rust `InputModeKnown`
 * (`crates/goat2-contracts/src/log/input_events.rs:118-126`) and RN `composerSendPresentation.ts:44-74`.
 */
enum class ComposerDispatchMode(
    val wireInputMode: String,
    val label: String,
) {
    STEER("steer", "Steer"),
    QUEUE("followup", "Queue"),
    COLLECT("collect", "Collect"),
    INTERRUPT("interrupt", "Restart"),
}

/**
 * Coroutine-scoped carrier propagating explicit [ComposerDispatchMode] across [GoatCoreClient.sendMessageWithOptions]
 * into [LiveGoatCoreClientActions.sendMessageWithOptions] without reflection or global mutable state.
 */
class ComposerDispatchModeContext(
    val dispatchMode: ComposerDispatchMode,
) : AbstractCoroutineContextElement(Key) {
    companion object Key : CoroutineContext.Key<ComposerDispatchModeContext>
}

/** Send-button presentation derived from running/steer/queue state (RN `composerSendPresentation.ts:8-74`). */
data class ComposerSendPresentation(
    val label: String,
    val action: ComposerDispatchMode?,
    val alternate: ComposerDispatchMode?,
    val offersFollowUpChoice: Boolean,
)

fun alternateComposerDispatchMode(activeTurnDefault: ComposerDispatchMode): ComposerDispatchMode =
    if (activeTurnDefault == ComposerDispatchMode.QUEUE) ComposerDispatchMode.STEER else ComposerDispatchMode.QUEUE

fun resolveComposerSendPresentation(
    editingQueuedMessage: Boolean = false,
    running: Boolean,
    localCommand: Boolean = false,
    canSteer: Boolean = true,
    followUpBehavior: ComposerDispatchMode = ComposerDispatchMode.STEER,
    deliveryDeferred: Boolean = false,
): ComposerSendPresentation {
    if (editingQueuedMessage) {
        return ComposerSendPresentation(
            label = "Update queued message",
            action = null,
            alternate = null,
            offersFollowUpChoice = false,
        )
    }
    if (!running || localCommand) {
        return ComposerSendPresentation(
            label = if (deliveryDeferred && !localCommand) "Queue" else "Send",
            action = null,
            alternate = null,
            offersFollowUpChoice = false,
        )
    }
    val action = if (canSteer) {
        when (followUpBehavior) {
            ComposerDispatchMode.STEER, ComposerDispatchMode.QUEUE, ComposerDispatchMode.INTERRUPT -> followUpBehavior
            ComposerDispatchMode.COLLECT -> ComposerDispatchMode.QUEUE
        }
    } else {
        ComposerDispatchMode.QUEUE
    }
    return ComposerSendPresentation(
        label = action.label,
        action = action,
        alternate = if (canSteer) alternateComposerDispatchMode(action) else null,
        offersFollowUpChoice = canSteer,
    )
}

/** Run stop escalation phase for Force Stop (`force_stop`) when a run ignores graceful Stop. */
enum class ThreadRunStopPhase {
    NONE,
    STOPPING,
    UNRESPONSIVE,
}

/** Optional capability interface for clients dispatching `orchestration_change` `force_stop`. */
interface ThreadForceStopClient {
    suspend fun forceStopThreadRun(
        threadId: String,
        runId: String? = null,
        reason: String? = null,
    ): CoreActionResult
}

/** Durable on-disk draft payload persisted per thread (mirrors iOS `ComposerDraftRecord`). */
data class PersistedThreadDraft(
    val draftText: String,
    val attachments: List<ComposerAttachment> = emptyList(),
    val updatedAtMs: Long = 0L,
    val recipient: String = "",
) {
    val isEmpty: Boolean
        get() = draftText.isEmpty() && attachments.isEmpty()
}

/** Persistence backend for [ThreadDraftStore] so unsent drafts survive app kill/relaunch. */
interface ThreadDraftPersistence {
    fun loadAll(): Map<String, PersistedThreadDraft>
    fun saveAll(drafts: Map<String, PersistedThreadDraft>)
}

/**
 * Schema-v1 JSON [SharedPreferences]-backed [ThreadDraftPersistence] (zero reflection, API 24-safe).
 */
class SharedPreferencesThreadDraftPersistence(
    private val preferences: SharedPreferences,
    private val key: String = PREFS_KEY_DRAFTS,
    /** Leaves out files that only this process may read; their private copy is saved as soon as it exists. */
    private val skipsTemporaryFiles: Boolean = false,
) : ThreadDraftPersistence {
    override fun loadAll(): Map<String, PersistedThreadDraft> {
        val raw = preferences.getString(key, null)?.trim().orEmpty()
        if (raw.isEmpty()) return emptyMap()
        return decodeDraftsJson(raw)
    }

    override fun saveAll(drafts: Map<String, PersistedThreadDraft>) {
        val kept = if (!skipsTemporaryFiles) drafts else {
            drafts.mapValues { (_, draft) -> draft.copy(attachments = draft.attachments.filterNot { it.hasTemporaryAddress }) }
        }
        if (kept.values.all { it.isEmpty }) {
            preferences.edit().remove(key).apply()
            return
        }
        preferences.edit().putString(key, encodeDraftsJson(kept)).apply()
    }

    companion object {
        const val SCHEMA_VERSION: Int = 1
        const val PREFS_NAME: String = "goat2_thread_drafts_v1"
        const val PREFS_KEY_DRAFTS: String = "drafts_v1"

        internal fun encodeDraftsJson(drafts: Map<String, PersistedThreadDraft>): String {
            val draftsObj = JSONObject()
            for ((threadId, record) in drafts) {
                if (record.isEmpty) continue
                val attArray = JSONArray()
                for (att in record.attachments) {
                    attArray.put(
                        JSONObject().apply {
                            put("id", att.id)
                            put("name", att.name)
                            put("kind", att.kind.name)
                            put("sizeLabel", att.sizeLabel)
                            att.mimeType?.let { put("mimeType", it) }
                            att.sizeBytes?.let { put("sizeBytes", it) }
                            att.uriString?.let { put("uriString", it) }
                        },
                    )
                }
                draftsObj.put(
                    threadId,
                    JSONObject().apply {
                        put("text", record.draftText)
                        if (record.recipient.isNotEmpty()) put("recipient", record.recipient)
                        put("attachments", attArray)
                        put("updatedAtMs", record.updatedAtMs)
                    },
                )
            }
            return JSONObject()
                .put("version", SCHEMA_VERSION)
                .put("drafts", draftsObj)
                .toString()
        }

        internal fun decodeDraftsJson(raw: String): Map<String, PersistedThreadDraft> {
            val root = runCatching { JSONObject(raw) }.getOrNull() ?: return emptyMap()
            val draftsObj = root.optJSONObject("drafts") ?: return emptyMap()
            val out = LinkedHashMap<String, PersistedThreadDraft>()
            val keys = draftsObj.keys()
            while (keys.hasNext()) {
                val threadId = keys.next()
                val obj = draftsObj.optJSONObject(threadId) ?: continue
                val text = obj.optString("text", "")
                val attArr = obj.optJSONArray("attachments")
                val attachments = buildList {
                    if (attArr != null) {
                        for (i in 0 until attArr.length()) {
                            val item = attArr.optJSONObject(i) ?: continue
                            val id = item.optString("id", "").trim()
                            val name = item.optString("name", "").trim()
                            if (name.isEmpty()) continue
                            val kind = runCatching {
                                AttachmentKind.valueOf(item.optString("kind", AttachmentKind.FILE.name))
                            }.getOrDefault(AttachmentKind.FILE)
                            add(
                                ComposerAttachment(
                                    id = id.ifEmpty { "att-${i + 1}" },
                                    name = name,
                                    kind = kind,
                                    sizeLabel = item.optString("sizeLabel", ""),
                                    mimeType = item.optString("mimeType", "").takeIf { it.isNotEmpty() },
                                    sizeBytes = if (item.has("sizeBytes") && !item.isNull("sizeBytes")) item.optLong("sizeBytes") else null,
                                    uriString = item.optString("uriString", "").takeIf { it.isNotEmpty() },
                                ),
                            )
                        }
                    }
                }
                val record = PersistedThreadDraft(
                    draftText = text,
                    attachments = attachments,
                    updatedAtMs = obj.optLong("updatedAtMs", 0L),
                    recipient = obj.optString("recipient", ""),
                )
                if (!record.isEmpty) {
                    out[threadId] = record
                }
            }
            return out
        }
    }
}

data class ThreadDraftEntry(
    val draftText: String = "",
    val recipient: String = "", // The other bot these words of a bot chat are for.
    val attachments: List<ComposerAttachment> = emptyList(),
    val draftRevision: Long = 0L,
    val isSending: Boolean = false,
    val sendReservationToken: Long = 0L,
    val nextAttachmentSeq: Int = 1,
    val expandedToolCallIds: Set<String> = emptySet(),
    val expandedRunFoldIds: Set<String> = emptySet(),
    val expandedWorkGroupIds: Set<String> = emptySet(),
    val expandedSubagentGroupIds: Set<String> = emptySet(),
    val inFlightActionTokens: Map<String, Long> = emptyMap(),
    val actionErrors: Map<String, String> = emptyMap(),
) {
    val inFlightActionIds: Set<String>
        get() = inFlightActionTokens.keys

    val isIdleAndEmpty: Boolean
        get() = !isSending &&
            draftText.isEmpty() &&
            attachments.isEmpty() &&
            expandedToolCallIds.isEmpty() &&
            expandedRunFoldIds.isEmpty() &&
            expandedWorkGroupIds.isEmpty() &&
            expandedSubagentGroupIds.isEmpty() &&
            inFlightActionTokens.isEmpty() &&
            actionErrors.isEmpty()
}

data class ThreadSendReservation(
    val revision: Long,
    val draftText: String,
    val attachments: List<ComposerAttachment>,
    val token: Long = 0L,
)

/**
 * Shared per-thread draft & in-flight action/send coordinator backed by a bounded LRU map and
 * optional durable [ThreadDraftPersistence] (`SharedPreferences`) so unsent drafts survive app
 * kill/relaunch (mirrors iOS `ComposerDraftStore.swift`).
 *
 * Every reservation carries a unique monotonic token so cancellation cleanup and completion
 * handlers are strictly idempotent and can never release a newer reservation.
 */
class ThreadDraftStore(
    private val maxEntries: Int = 32,
    persistence: ThreadDraftPersistence? = defaultPersistence,
    private val clockMs: () -> Long = System::currentTimeMillis,
) {
    private val lock = Any()
    private val nextReservationToken = AtomicLong(0L)
    private val flows = LinkedHashMap<String, MutableStateFlow<ThreadDraftEntry>>(16, 0.75f, true)
    private val persistedTimestamps = HashMap<String, Long>()
    private val touchedKeys = HashSet<String>()
    /** Drafts whose message the outbox already holds, by the revision that was sent. They are not saved again. */
    private val handedOver = HashMap<String, Long>()
    private var activePersistence: ThreadDraftPersistence? = persistence
    @Volatile
    var lastPersistenceError: String? = null
        private set

    init {
        if (persistence != null) {
            hydrateLockedFrom(persistence)
        }
    }

    /** Attaches durable persistence after construction, merging persisted drafts for untouched keys. */
    fun attachPersistence(persistence: ThreadDraftPersistence) = synchronized(lock) {
        activePersistence = persistence
        hydrateLockedFrom(persistence)
        persistDraftsLocked()
    }

    fun observe(threadId: String): StateFlow<ThreadDraftEntry> = synchronized(lock) {
        getOrCreateLocked(threadId).asStateFlow()
    }

    fun get(threadId: String): ThreadDraftEntry = synchronized(lock) {
        flows[threadId]?.value ?: ThreadDraftEntry()
    }

    fun put(threadId: String, entry: ThreadDraftEntry) = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val prev = flow.value
        flow.value = entry
        touchedKeys.add(threadId)
        pruneLocked(keepThreadId = threadId)
        if (draftContentChanged(prev, entry)) {
            updateTimestampLocked(threadId, entry)
            persistDraftsLocked()
        }
    }

    fun mutate(threadId: String, transform: (ThreadDraftEntry) -> ThreadDraftEntry): ThreadDraftEntry =
        synchronized(lock) {
            val flow = getOrCreateLocked(threadId)
            val prev = flow.value
            val next = transform(prev)
            flow.value = next
            touchedKeys.add(threadId)
            pruneLocked(keepThreadId = threadId)
            if (draftContentChanged(prev, next)) {
                updateTimestampLocked(threadId, next)
                persistDraftsLocked()
            }
            next
        }

    fun tryReserveSend(threadId: String): ThreadSendReservation? = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        if (current.isSending) return null
        val token = nextReservationToken.incrementAndGet()
        val reservation = ThreadSendReservation(
            revision = current.draftRevision,
            draftText = current.draftText,
            attachments = current.attachments,
            token = token,
        )
        flow.value = current.copy(isSending = true, sendReservationToken = token)
        reservation
    }

    fun finishSend(
        threadId: String,
        reservation: ThreadSendReservation,
        clearDraftIfUnchanged: Boolean,
    ) = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        if (!current.isSending) return@synchronized
        if (reservation.token != 0L && current.sendReservationToken != reservation.token) {
            return@synchronized
        }
        val wasHandedOver = handedOver.remove(threadId) != null
        val shouldClear = clearDraftIfUnchanged && current.draftRevision == reservation.revision
        val next = if (shouldClear) {
            current.copy(
                draftText = "",
                attachments = emptyList(),
                draftRevision = current.draftRevision + 1L,
                isSending = false,
                sendReservationToken = 0L,
            )
        } else {
            current.copy(isSending = false, sendReservationToken = 0L)
        }
        flow.value = next
        pruneLocked(keepThreadId = threadId)
        if (wasHandedOver || draftContentChanged(current, next)) {
            updateTimestampLocked(threadId, next)
            persistDraftsLocked()
        }
    }

    internal fun markHandedOver(threadId: String, reservation: ThreadSendReservation) = synchronized(lock) {
        val entry = getOrCreateLocked(threadId).value
        if (!entry.isSending || entry.sendReservationToken != reservation.token) return@synchronized
        handedOver[threadId] = reservation.revision
        persistDraftsLocked()
    }

    internal fun tryReserveAction(threadId: String, actionId: String): ThreadActionReservation? =
        synchronized(lock) {
            val flow = getOrCreateLocked(threadId)
            val current = flow.value
            if (actionId in current.inFlightActionTokens) return null
            val token = nextReservationToken.incrementAndGet()
            flow.value = current.copy(
                inFlightActionTokens = current.inFlightActionTokens + (actionId to token),
                actionErrors = current.actionErrors - actionId,
            )
            ThreadActionReservation(actionId = actionId, token = token)
        }

    internal fun finishAction(
        threadId: String,
        reservation: ThreadActionReservation,
        errorMessage: String? = null,
    ) = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        if (current.inFlightActionTokens[reservation.actionId] != reservation.token) return@synchronized
        val nextErrors = if (errorMessage != null) {
            current.actionErrors + (reservation.actionId to errorMessage)
        } else {
            current.actionErrors - reservation.actionId
        }
        flow.value = current.copy(
            inFlightActionTokens = current.inFlightActionTokens - reservation.actionId,
            actionErrors = nextErrors,
        )
        pruneLocked(keepThreadId = threadId)
    }

    /**
     * Ownership-checked cancellation cleanup: releases ONLY the exact reservation identified by
     * `(actionId, token)` so a stale completion callback can never free a newer reservation.
     */
    internal fun releaseInFlightAction(
        threadId: String,
        actionId: String,
        token: Long,
    ) = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        if (current.inFlightActionTokens[actionId] == token) {
            flow.value = current.copy(
                inFlightActionTokens = current.inFlightActionTokens - actionId,
            )
            pruneLocked(keepThreadId = threadId)
        }
    }

    fun setActionError(
        threadId: String,
        actionId: String,
        errorMessage: String?,
    ) = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        val nextErrors = if (errorMessage != null) {
            current.actionErrors + (actionId to errorMessage)
        } else {
            current.actionErrors - actionId
        }
        flow.value = current.copy(actionErrors = nextErrors)
        pruneLocked(keepThreadId = threadId)
    }

    fun clear() = synchronized(lock) {
        flows.values.forEach { it.value = ThreadDraftEntry() }
        flows.clear()
        persistedTimestamps.clear()
        touchedKeys.clear()
        handedOver.clear()
        persistDraftsLocked()
    }

    fun size(): Int = synchronized(lock) {
        flows.values.count { !it.value.isIdleAndEmpty }
    }

    private fun getOrCreateLocked(threadId: String): MutableStateFlow<ThreadDraftEntry> =
        flows.getOrPut(threadId) { MutableStateFlow(ThreadDraftEntry()) }

    private fun draftContentChanged(prev: ThreadDraftEntry, next: ThreadDraftEntry): Boolean =
        prev.draftText != next.draftText || prev.attachments != next.attachments || prev.recipient != next.recipient

    private fun updateTimestampLocked(threadId: String, entry: ThreadDraftEntry) {
        if (entry.draftText.isEmpty() && entry.attachments.isEmpty()) {
            persistedTimestamps.remove(threadId)
        } else {
            persistedTimestamps[threadId] = clockMs()
        }
    }

    private fun hydrateLockedFrom(persistence: ThreadDraftPersistence) {
        val loaded = try {
            lastPersistenceError = null
            persistence.loadAll()
        } catch (error: Throwable) {
            lastPersistenceError = error.message ?: "Could not load drafts."
            return
        }
        // The newest is read last, so it also counts as the most recently used.
        for ((threadId, record) in loaded.entries.sortedBy { it.value.updatedAtMs }.takeLast(MAX_SAVED_DRAFTS)) {
            if (record.isEmpty || threadId in touchedKeys) continue
            val flow = getOrCreateLocked(threadId)
            if (flow.value.isSending) continue
            val maxSeq = record.attachments.mapNotNull { att ->
                att.id.removePrefix("att-").toIntOrNull()
            }.maxOrNull() ?: 0
            flow.value = flow.value.copy(
                draftText = record.draftText,
                recipient = record.recipient,
                attachments = record.attachments,
                nextAttachmentSeq = maxOf(flow.value.nextAttachmentSeq, maxSeq + 1),
            )
            persistedTimestamps[threadId] = record.updatedAtMs
        }
    }

    private fun persistDraftsLocked() {
        val backend = activePersistence ?: return
        val snapshot = LinkedHashMap<String, PersistedThreadDraft>()
        for ((threadId, flow) in flows) {
            val entry = flow.value
            if (entry.draftText.isEmpty() && entry.attachments.isEmpty()) continue
            if (handedOver[threadId] == entry.draftRevision) continue
            snapshot[threadId] = PersistedThreadDraft(
                draftText = entry.draftText,
                recipient = entry.recipient,
                attachments = entry.attachments,
                updatedAtMs = persistedTimestamps[threadId] ?: clockMs(),
            )
        }
        try {
            backend.saveAll(snapshot)
            lastPersistenceError = null
        } catch (error: Throwable) {
            lastPersistenceError = error.message ?: "Could not save drafts."
        }
    }

    private fun pruneLocked(keepThreadId: String) {
        val iterator = flows.entries.iterator()
        while (flows.size > maxEntries && iterator.hasNext()) {
            val (id, flow) = iterator.next()
            val entry = flow.value
            if (id != keepThreadId &&
                !entry.isSending &&
                // Text and files nobody sent are the person's work; only opened threads are forgotten.
                entry.draftText.isEmpty() && entry.attachments.isEmpty() &&
                entry.inFlightActionTokens.isEmpty() &&
                flow.subscriptionCount.value == 0
            ) {
                iterator.remove()
                persistedTimestamps.remove(id)
            }
        }
    }

    companion object {
        @Volatile
        var defaultPersistence: ThreadDraftPersistence? = null

        /** Drafts of threads nobody opens again would otherwise add up forever. */
        internal const val MAX_SAVED_DRAFTS: Int = 200

        fun createSharedPreferencesPersistence(context: Context): ThreadDraftPersistence =
            SharedPreferencesThreadDraftPersistence(
                context.applicationContext.getSharedPreferences(
                    SharedPreferencesThreadDraftPersistence.PREFS_NAME,
                    Context.MODE_PRIVATE,
                ),
                skipsTemporaryFiles = true,
            )

        private var processStore: Pair<ThreadDraftPersistence, ThreadDraftStore>? = null

        /** The one store of the app's real client. Two activities each saving their own would undo each other's drafts. */
        @Synchronized
        fun forProcess(): ThreadDraftStore {
            val saved = defaultPersistence ?: return ThreadDraftStore()
            processStore?.takeIf { it.first === saved }?.let { return it.second }
            return ThreadDraftStore(persistence = saved).also { processStore = saved to it }
        }

        fun installDefaultPersistence(context: Context): ThreadDraftPersistence =
            createSharedPreferencesPersistence(context).also { defaultPersistence = it }
    }
}

data class ThreadUiState(
    val threadId: String = "",
    val title: String = "Thread",
    val environmentName: String = "",
    val modelLabel: String = "",
    val isStreaming: Boolean = false,
    val isOffline: Boolean = false,
    val isSending: Boolean = false,
    val items: List<ThreadFeedItem> = emptyList(),
    val unreadBelowCount: Int = 0,
    val outbox: List<OutboxMessageItem> = emptyList(),
    val draftText: String = "",
    val attachments: List<ComposerAttachment> = emptyList(),
    val composerSelection: ComposerSelection = ComposerSelection(),
    val availableModels: List<ComposerModelOption> = emptyList(),
    val activeTrigger: ActiveTriggerQuery? = null,
    val autocompleteSuggestions: List<ComposerSuggestion> = emptyList(),
    val popoverState: ComposerPopoverState? = null,
    val promptSuggestion: ComposerPromptSuggestion? = null,
    val promptSuggestionEnvironmentId: String = "",
    val promptSuggestionRawThreadId: String = "",
    val isSideChat: Boolean = false,
    val isPlanMode: Boolean = false,
    val expandedToolCallIds: Set<String> = emptySet(),
    val expandedRunFoldIds: Set<String> = emptySet(),
    val expandedWorkGroupIds: Set<String> = emptySet(),
    val expandedSubagentGroupIds: Set<String> = emptySet(),
    val runBoundaries: List<ThreadRunBoundary> = emptyList(),
    val presentationRows: List<ThreadFeedPresentationRow> = emptyList(),
    val subagentPill: SubagentPillSegment? = null,
    val showModelPickerSheet: Boolean = false,
    val showAttachPickerSheet: Boolean = false,
    val showStatusSheet: Boolean = false,
    val statusSnapshot: ThreadSessionStatusSnapshot? = null,
    val followUpBehavior: ComposerDispatchMode = ComposerDispatchMode.STEER,
    val canSteerActiveTurn: Boolean = true,
    val sendPresentation: ComposerSendPresentation = resolveComposerSendPresentation(
        running = isStreaming,
        canSteer = canSteerActiveTurn,
        followUpBehavior = followUpBehavior,
        deliveryDeferred = isOffline || outbox.any { !it.isInternalDelivery },
    ),
    val runStopPhase: ThreadRunStopPhase = ThreadRunStopPhase.NONE,
    val isForceStopping: Boolean = false,
    val feedbackMessage: String? = null,
    val hasSnapshot: Boolean = false,
    /** Nothing of the thread is here yet, and its card shows no open request: see [allowsColdSend]. */
    val canSendCold: Boolean = false,
    val hasPendingApproval: Boolean = false,
    val localWorkspaceAvailable: Boolean = false,
    val projectName: String = "",
    val inFlightActionIds: Set<String> = emptySet(),
    val actionErrors: Map<String, String> = emptyMap(),
    val connectionPhase: ComposerConnectionPhase = ComposerConnectionPhase.CONNECTED,
    val snapshotCapturedAtMs: Long? = null,
    val liveReconnectStartedAtMs: Long? = null,
    /** Newer messages are on their way while saved ones already show. */
    val isSyncing: Boolean = false,
    val enterBehavior: si.goat.mobile.features.settings.notifications.SettingsReturnKeyBehavior =
        si.goat.mobile.features.settings.notifications.SettingsReturnKeyBehavior.SEND_MESSAGE,
    val feedLoadState: ThreadFeedLoadState =
        if (hasSnapshot) ThreadFeedLoadState.Ready else ThreadFeedLoadState.Loading,
    val hasSecrets: Boolean = false,
) {
    val isComposerReady: Boolean get() = hasSnapshot || canSendCold

    val canSend: Boolean
        get() = isComposerReady && !isSending && (draftText.isNotBlank() || attachments.isNotEmpty() || hasSecrets)

    val canForceStop: Boolean
        get() = isStreaming && runStopPhase == ThreadRunStopPhase.UNRESPONSIVE && !isOffline && !isForceStopping
}

/**
 * Whether a message may leave before the thread's first page is here (iOS `ThreadDetailViewModel+ColdSend.swift`). Only the card is
 * known then. While it asks for something, what is typed could be meant as the answer.
 */
internal fun allowsColdSend(card: ThreadSummary?): Boolean =
    card != null && !card.isArchived && !card.needsAttention && card.threadStatus !in COLD_SEND_WAITS

private val COLD_SEND_WAITS = setOf(ThreadListStatus.INPUT, ThreadListStatus.APPROVAL, ThreadListStatus.REQUEST, ThreadListStatus.LIMITED)

/** User bubbles keep their compact typography. Use the shared fence grammar for every message (N19-408). */
internal fun parseMarkdownBlocks(raw: String): List<MarkdownBlock> {
    val blocks = parseRichBlocks(raw)
    return buildList {
        blocks.forEachIndexed { index, block ->
            when (block) {
                is RichBlock.Heading -> add(MarkdownBlock.Heading(block.text, block.level))
                is RichBlock.Paragraph -> add(MarkdownBlock.Paragraph(block.text))
                is RichBlock.ListBlock -> if (!block.ordered) {
                    block.items.forEach { add(MarkdownBlock.Bullet(it.toMarkdown())) }
                } else {
                    block.items.forEachIndexed { i, item -> add(MarkdownBlock.Paragraph("${block.start + i}. ${item.toMarkdown()}")) }
                }
                is RichBlock.Fence -> add(MarkdownBlock.CodeBlock(block.info.ifBlank { null }, block.code))
                else -> {
                    val end = blocks.getOrNull(index + 1)?.sourceOffset ?: raw.length
                    val start = block.sourceOffset.coerceIn(0, raw.length)
                    val clampedEnd = end.coerceIn(start, raw.length)
                    val fallbackText = raw.substring(start, clampedEnd).trimEnd()
                    if (fallbackText.isNotEmpty()) add(MarkdownBlock.Paragraph(fallbackText))
                }
            }
        }
    }
}

/**
 * Detects an active `@mention`, `/slash`, `$skill`, or `#pr` token at [cursor] using
 * [ComposerTriggerDetector] (currency guard for `$100`/`$5k`, markdown code-fence & inline
 * backtick suppression, and mid-text caret awareness).
 */
internal fun detectActiveComposerTrigger(
    draftText: String,
    cursor: Int = draftText.length,
): ActiveTriggerQuery? {
    val detected = ComposerTriggerDetector.detect(draftText, cursor) ?: return null
    val trigger = when (detected.kind) {
        ComposerTriggerKind.PATH -> SuggestionTrigger.MENTION
        ComposerTriggerKind.SLASH_COMMAND -> SuggestionTrigger.SLASH
        ComposerTriggerKind.SKILL -> SuggestionTrigger.SKILL
        ComposerTriggerKind.PULL_REQUEST -> SuggestionTrigger.PULL_REQUEST
    }
    return ActiveTriggerQuery(
        trigger = trigger,
        startIndex = detected.rangeStart,
        query = detected.query,
        endIndex = detected.rangeEnd,
    )
}

internal fun filterComposerSuggestions(
    suggestions: List<ComposerSuggestion>,
    activeTrigger: ActiveTriggerQuery?,
): List<ComposerSuggestion> {
    if (activeTrigger == null) return emptyList()
    val needle = activeTrigger.query.lowercase()
    return suggestions.filter { item ->
        item.trigger == activeTrigger.trigger &&
            (needle.isEmpty() ||
                item.title.lowercase().contains(needle) ||
                item.subtitle.lowercase().contains(needle))
    }
}

/** Git controls show only once the thread is known to have a local workspace (pass 7 N8-304). */
internal fun threadLocalWorkspaceAvailable(snapshot: ThreadDetailSnapshot?): Boolean =
    snapshot?.localWorkspaceAvailable == true

/** Restoring an outbox from a previous draft store can reuse an id already assigned in this draft. */
internal fun ThreadDraftEntry.appendDraftFiles(files: List<ComposerAttachment>): ThreadDraftEntry {
    val ids = attachments.mapTo(hashSetOf()) { it.id }
    var next = nextAttachmentSeq
    val added = files.map { file ->
        if (file.id.isNotBlank() && ids.add(file.id)) file else {
            var id: String
            do { id = "att-" + next++ } while (!ids.add(id))
            file.copy(id = id)
        }
    }
    return copy(attachments = attachments + added, nextAttachmentSeq = next, draftRevision = draftRevision + 1)
}
