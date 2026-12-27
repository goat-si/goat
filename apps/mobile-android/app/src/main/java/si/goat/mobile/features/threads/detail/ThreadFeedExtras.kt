package si.goat.mobile.features.threads.detail

import androidx.compose.runtime.Immutable
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.FeedPreparationFailure
import si.goat.mobile.core.rpc.FeedRowFactsStore
import si.goat.mobile.core.rpc.InheritedHistory
import si.goat.mobile.core.rpc.InheritedHistoryStore
import si.goat.mobile.core.rpc.LiveThreadWorkStore
import si.goat.mobile.core.rpc.RPC_OUTCOME_UNKNOWN
import si.goat.mobile.core.rpc.RunEndRows
import si.goat.mobile.core.rpc.unwrapLiveCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadMessageKind

/** The failed preparation that still holds the queue. [isBusy] from the tap until the computer answers with a new state. */
internal data class ThreadPreparationState(val itemId: String, val failure: FeedPreparationFailure, val isBusy: Boolean)

/** What the feed draws and does beyond [ThreadFeedActions]. */
@Immutable
internal data class ThreadFeedExtras(
    val planDecisions: Map<String, ThreadPlanDecision> = emptyMap(),
    val preparation: ThreadPreparationState? = null,
    val inherited: InheritedHistory? = null,
    /** Every message of the loaded conversation in order, also the ones a closed fold hides. */
    val messages: List<ThreadFeedItem> = emptyList(),
    val controller: ThreadFeedExtrasController? = null,
) {
    /** The thread a row came from when it is not this one: files, details and forks of it belong there. */
    fun sourceThreadOf(row: ThreadFeedRow): String? {
        val history = inherited ?: return null
        val itemId = when (row) {
            is ThreadFeedRow.Message -> row.message.item.id
            is ThreadFeedRow.WorkRow -> row.activity.resolvedTurnItemId
            is ThreadFeedRow.HtmlRender -> row.itemId
            is ThreadFeedRow.McpApp -> row.itemId
            is ThreadFeedRow.RunFold -> return history.sourceByRunId[row.fold.runId.substringBefore(":steer:")]
            else -> return null
        }
        return history.sourceByItemId[itemId]
    }
}

/** Plan decisions, workspace retries and the conversation a fork inherited, for one open thread. */
internal class ThreadFeedExtrasController(
    private val threadId: String,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val dispatch: suspend (method: String, params: JSONObject) -> CoreActionResult,
    private val onError: (CoreActionResult) -> Unit,
    liveWorkStore: LiveThreadWorkStore = LiveThreadWorkStore.shared,
) {
    private val scoped = HostScopedThreadId.parse(threadId)
    /** The thread on screen, as its computer names it. */
    val openThreadId: String get() = scoped.threadId
    private val historyKey = HostScopedThreadId.format(scoped.environmentId, scoped.threadId)
    private val _state = MutableStateFlow(ThreadFeedExtras(controller = this))
    val state: StateFlow<ThreadFeedExtras> = _state.asStateFlow()
    /** The preparations the person already retried, each named with its time: a new failure can carry the same id. */
    private val retried = MutableStateFlow<Set<String>>(emptySet())
    private val coordinators = ConcurrentHashMap<String, ThreadControlCoordinator>()

    /** Emits when the rows have to be made again. */
    val changes: Flow<Any?> = combine(InheritedHistoryStore.histories.map { it[historyKey] }.distinctUntilChanged(), retried) { history, keys -> history to keys }

    private val inherited: InheritedHistory? get() = InheritedHistoryStore.of(historyKey)
    val inheritedHistory: InheritedHistory? get() = inherited
    val hasMoreInherited: Boolean get() = inherited?.hasMore == true
    @Volatile private var inheritedLines = PART_LINES

    // ---- Rows ----

    /**
     * Web `projectThread.ts` replacePreparation: only the last failed preparation counts, and none once a run started after it.
     * The rows it takes out were answered by that run.
     */
    fun settlePreparations(snapshot: ThreadDetailSnapshot): ThreadDetailSnapshot {
        liveWork.items = snapshot.items
        val failures = snapshot.items.filter { it.toolCall?.itemType == PREPARATION && it.toolCall.isSevereError }
        val latest = failures.firstOrNull()
        val open = latest?.takeUnless { isAnswered(it, snapshot) }
        _state.update { it.copy(preparation = open?.let(::preparationState)) }
        if (latest == null) return snapshot
        return snapshot.copy(items = snapshot.items.filterNot { it.toolCall?.itemType == PREPARATION && it.toolCall.isSevereError && it !== open })
    }

    private fun isAnswered(failure: ThreadFeedItem, snapshot: ThreadDetailSnapshot): Boolean {
        val failedAt = failure.createdAtEpochMs
        val ranLater = failedAt != null && snapshot.runBoundaries.any { it.runId != failure.runId && (it.startedAtEpochMs ?: 0L) > failedAt }
        return ranLater || snapshot.items.takeWhile { it !== failure }.any { it.runId != null && it.runId != failure.runId && it.kind == ThreadMessageKind.ASSISTANT }
    }

    private fun preparationState(item: ThreadFeedItem): ThreadPreparationState? {
        val failure = FeedRowFactsStore.of(item.id)?.preparation ?: return null
        return ThreadPreparationState(item.id, failure, isBusy = item.attemptKey() in retried.value)
    }

    private fun ThreadFeedItem.attemptKey() = "$id@${seq ?: createdAtEpochMs}"

    /** The setup card shows no failure the person already answered with Retry. */
    fun showsFailedSetup(): Boolean = _state.value.preparation?.isBusy == false

    /** Puts the inherited conversation before the thread's own. Its lines have no place in this thread's count. */
    fun withInherited(snapshot: ThreadDetailSnapshot): ThreadDetailSnapshot {
        val history = inherited
        val ownIds = if (history == null) emptySet() else snapshot.items.mapTo(HashSet()) { it.id }
        // An id both threads use is this thread's own row, and its details are read here.
        val shown = if (history == null || ownIds.none { it in history.sourceByItemId }) history else history.copy(sourceByItemId = history.sourceByItemId - ownIds)
        _state.update { if (it.inherited === shown || it.inherited == shown) it else it.copy(inherited = shown) }
        val own = if (history == null) snapshot.items else snapshot.items + history.items.filterNot { it.id in ownIds }
        val items = RunEndRows.withoutRepeatedErrors(own)
        if (history == null) return if (items.size == snapshot.items.size) snapshot else snapshot.copy(items = items)
        return snapshot.copy(items = items, runBoundaries = history.boundaries + snapshot.runBoundaries)
    }

    /** Gives a stopped run its own row, which no fold and no "Tool calls" setting hides, and a running retry its live row. */
    fun decorate(source: ThreadFeedSource): ThreadFeedSource = source.copy(entries = source.entries.map { entry ->
        if (entry !is ThreadFeedSourceEntry.Activity) return@map entry
        val facts = FeedRowFactsStore.of(entry.activity.resolvedTurnItemId) ?: return@map entry
        when {
            facts.runEnd != null && entry.activity.kind != ThreadFeedItemKind.ERROR ->
                entry.copy(activity = entry.activity.copy(kind = ThreadFeedItemKind.RUN_INTERRUPT_RESULT, isProminentItem = true))
            facts.isRetrying && entry.activity.runId == source.latestRun?.takeIf { it.isUnsettled }?.runId ->
                entry.copy(activity = entry.activity.copy(lifecycle = ThreadFeedLifecycle.IN_PROGRESS, liveLabel = entry.activity.label))
            else -> entry
        }
    })

    fun noteMessages(source: ThreadFeedSource) {
        val messages = source.entries.mapNotNull { (it as? ThreadFeedSourceEntry.Message)?.message?.item }
        _state.update { if (it.messages == messages) it else it.copy(messages = messages) }
    }

    // ---- Plans ----

    /** Sends in the thread's own scope, so scrolling the card away does not take the decision back. */
    suspend fun decidePlan(itemId: String, decision: ThreadPlanDecision, send: suspend () -> CoreActionResult): CoreActionResult {
        val held = _state.value.planDecisions[itemId]
        if (held != null) return CoreActionResult.Rejected("This plan was already answered.")
        note(itemId, ThreadPlanDecision.SENDING)
        return scope.async {
            var result: CoreActionResult? = null
            try {
                send().also { result = it }
            } finally {
                val isTaken = result == CoreActionResult.Accepted || result is CoreActionResult.QueuedOffline
                note(itemId, decision.takeIf { isTaken })
            }
        }.await()
    }

    private fun note(itemId: String, decision: ThreadPlanDecision?) = _state.update {
        it.copy(planDecisions = if (decision == null) it.planDecisions - itemId else it.planDecisions + (itemId to decision))
    }

    // ---- Answers from a page or card ----

    private val answers = MutableStateFlow<Set<String>>(emptySet())

    /** Sends what a button in a page or card asked for. A second tap while the first is on its way sends nothing. */
    fun sendFollowUp(text: String, onResult: (CoreActionResult) -> Unit, send: suspend (String) -> CoreActionResult) {
        val clean = text.trim().ifEmpty { return }
        if (clean in answers.value) return
        answers.update { it + clean }
        scope.launch {
            try {
                onResult(send(clean))
            } finally {
                answers.update { it - clean }
            }
        }
    }

    // ---- Workspace preparation ----

    /** `retry_thread` prepares the workspace again and then starts the messages that wait. It sends no new message. */
    fun retryPreparation(skipSetup: Boolean) {
        val target = _state.value.preparation?.takeUnless { it.isBusy } ?: return
        if (if (skipSetup) !target.failure.canSkipSetup else !target.failure.canRetry) return
        val item = coreClient.observeThread(threadId).value?.items?.firstOrNull { it.id == target.itemId } ?: return
        val attempt = item.attemptKey()
        if (attempt in retried.value) return
        retried.update { it + attempt }
        scope.launch {
            val params = JSONObject().put("threadId", scoped.threadId)
            // The host skips only for the refusal the person saw, so it wants that run's id.
            if (skipSetup) params.put("skipSetup", true).put("expectedRunId", target.failure.runId)
            val result = try {
                dispatch("retry_thread", params)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                CoreActionResult.Rejected("Could not retry (${error::class.simpleName}).")
            }
            if (result != CoreActionResult.Accepted) {
                retried.update { it - attempt }
                onError(result)
            }
        }
    }

    // ---- Other threads this one shows ----

    fun threadKeyOf(rawThreadId: String): String = HostScopedThreadId.format(scoped.environmentId, rawThreadId)

    internal val liveWork = ThreadLiveWorkActions(coreClient, historyKey, liveWorkStore)

    /** The host looks a run up in the log of the thread it ran in. */
    fun threadKeyOfRun(runId: String): String = inherited?.sourceByRunId?.get(runId)?.let(::threadKeyOf) ?: threadId

    fun threadKeyOfItem(itemId: String): String = _state.value.inherited?.sourceByItemId?.get(itemId)?.let(::threadKeyOf) ?: threadId

    fun fetchTurnItem(itemId: String, runId: String?, onFailed: (String) -> Unit, onLoaded: (JSONObject) -> Unit) {
        val key = threadKeyOfItem(itemId)
        val coordinator = coordinators.getOrPut(key) { ThreadControlCoordinator(key, scoped.environmentId, coreClient, scope, onFeedback = onFailed) }
        coordinator.fetchTurnItem(itemId, runId, onError = onFailed, onLoaded = onLoaded)
    }

    /** Reads the next older inherited part, with the same patience as the thread's own pages. It can have nothing to show. */
    suspend fun loadOlderInherited(): CoreActionResult {
        val history = inherited?.takeIf { it.hasMore } ?: return CoreActionResult.Accepted
        val (transport, machine) = ThreadRequestWireParser.resolveFleetTransportAndMachine(coreClient, scoped.environmentId.ifBlank { null })
        val params = JSONObject().put("threadId", scoped.threadId).put("before", 1L).put("includeInherited", true)
        history.nextCursor?.let { params.put("inheritedCursor", JSONObject(it)) }
        machine?.let { params.put("machine", it) }
        var answer = readInherited(transport, params.put("limit", inheritedLines))
        if (answer is CoreValueResult.Failure && answer.errorCode == RPC_OUTCOME_UNKNOWN && inheritedLines > FEW_LINES) {
            inheritedLines = FEW_LINES
            answer = readInherited(transport, params.put("limit", inheritedLines))
        }
        return when (answer) {
            is CoreValueResult.Failure -> {
                if ("inherited cursor" in answer.message) InheritedHistoryStore.startOver(historyKey)
                if (answer.isUnavailable) CoreActionResult.Unavailable(answer.message) else CoreActionResult.Rejected(answer.message)
            }
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(answer.value) }.getOrNull()
                val part = root?.optJSONObject("inheritedHistory") ?: root?.optJSONObject("page")?.optJSONObject("inheritedHistory")
                InheritedHistoryStore.receiveOlder(historyKey, part ?: JSONObject().put("status", "incomplete"))
                CoreActionResult.Accepted
            }
        }
    }

    private suspend fun readInherited(transport: String?, params: JSONObject): CoreValueResult<String> {
        val live = coreClient.unwrapLiveCoreClient()?.runtime
        if (live != null) return live.outboxSync.openLoader.also { it.attach(live) }.readPageOverOneConnection(scoped, transport, params)
        val rpc = coreClient as? LiveViewHostRpc ?: return CoreValueResult.Failure("This action requires a connected host.", isUnavailable = true)
        return rpc.performLiveViewRpc(transport, "read_page", params, null)
    }

    private companion object {
        const val PREPARATION = "workspace_preparation"
        const val PART_LINES = 100
        const val FEW_LINES = 25
    }
}

/** The messages Find looks through, newest first: what the feed shows and what its closed folds hide. */
internal fun findableMessages(rows: List<ThreadFeedRow>, messages: List<ThreadFeedItem>): List<ThreadFeedItem> {
    val shown = rows.mapNotNull { (it as? ThreadFeedRow.Message)?.message?.item }
    val hiddenIds = rows.asSequence().filterIsInstance<ThreadFeedRow.RunFold>().filterNot { it.expanded }.flatMapTo(HashSet()) { it.fold.hiddenEntryIds }
    if (hiddenIds.isEmpty()) return shown.asReversed()
    val shownIds = shown.mapTo(HashSet()) { it.id }
    val known = messages.filter { it.id in shownIds || it.id in hiddenIds }
    val knownIds = known.mapTo(HashSet()) { it.id }
    return (known + shown.filterNot { it.id in knownIds }).asReversed()
}
