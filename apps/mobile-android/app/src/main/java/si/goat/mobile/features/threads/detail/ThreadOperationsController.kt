package si.goat.mobile.features.threads.detail

import androidx.compose.runtime.compositionLocalOf
import java.util.UUID
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.RustNormalizedHostFrame
import si.goat.mobile.core.ffi.RustRootCardsPageQuery
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.GoalControlAction
import si.goat.mobile.features.threads.PersistenceControlAction
import si.goat.mobile.features.threads.ThreadControlOperationsClient
import si.goat.mobile.features.threads.agents.SubagentEntry
import si.goat.mobile.features.threads.agents.canStopAgentSheetEntry
import si.goat.mobile.features.threads.agents.nativeStopTarget
import si.goat.mobile.features.threads.agents.stopNativeAgent
import si.goat.mobile.features.threads.resolveLiveThreadRuntime
import si.goat.mobile.features.threads.resolveThreadControlOperationsClient
import si.goat.mobile.navigation.GoatThreadRef

/** The open thread's operations, shared by its header menu and its composer banners. Null outside a thread screen. */
internal val LocalThreadOperations = compositionLocalOf<ThreadOperationsController?> { null }

internal data class ThreadOperationsPending(
    /** Actions whose call has not returned yet. */
    val inFlight: Set<String> = emptySet(),
    /** An accepted pause or resume is not done until the card shows it. */
    val persistence: ThreadPersistenceStatus? = null,
    val persistenceRunId: String? = null,
    /** Tasks an accepted Stop has not ended yet. */
    val stoppingTaskIds: Set<String> = emptySet(),
    /** Agents an accepted Stop has not ended yet. */
    val stoppingAgentIds: Set<String> = emptySet(),
) {
    val isStoppingWork: Boolean get() = stoppingTaskIds.isNotEmpty() || stoppingAgentIds.isNotEmpty()
}

/**
 * Reads what the host says about one thread beyond its messages (goal, wait on the model, pauses, background
 * processes, tasks) and runs the commands that go with it.
 *
 * The card comes from the live card frames. The local card store fills it when the screen opens and again when the
 * thread's list row changes. The thread log is the last resort.
 */
internal class ThreadOperationsController(
    private val coreClient: GoatCoreClient,
    private val threadKey: String,
    private val ref: GoatThreadRef,
    private val scope: CoroutineScope,
    private val onFeedback: (String) -> Unit,
    private val confirmTimeoutMs: Long = CONFIRM_TIMEOUT_MS,
    private val stopRetryAfterMs: Long = STOP_RETRY_AFTER_MS,
    private val readStoredCard: (suspend () -> JSONObject?)? = null,
) {
    private val _card = MutableStateFlow<ThreadOperationalCard?>(null)
    val card: StateFlow<ThreadOperationalCard?> = _card.asStateFlow()
    private val _tasks = MutableStateFlow<ThreadTaskList?>(null)
    val tasks: StateFlow<ThreadTaskList?> = _tasks.asStateFlow()
    private val _pending = MutableStateFlow(ThreadOperationsPending())
    val pending: StateFlow<ThreadOperationsPending> = _pending.asStateFlow()

    private var persistenceTimeout: Job? = null
    private var stopTimeout: Job? = null
    private var agentsTimeout: Job? = null
    private val _asksToClearGoal = MutableStateFlow(false)

    /** The person chose Clear, in the sheet or in the thread menu, and has not confirmed it. */
    val asksToClearGoal: StateFlow<Boolean> = _asksToClearGoal.asStateFlow()
    private val acceptedFrames = AtomicLong()

    private val controls: ThreadControlOperationsClient? get() = resolveThreadControlOperationsClient(coreClient)
    val canControl: Boolean get() = controls != null

    /** Collects until the caller leaves the screen. */
    suspend fun run(): Unit = coroutineScope {
        // Started here, before the stored card is read, so no card sent meanwhile is missed.
        launch(start = CoroutineStart.UNDISPATCHED) {
            var route: AutoCloseable? = null
            try {
                coreClient.workspace.map { resolveLiveThreadRuntime(coreClient) }.distinctUntilChanged().collect { runtime ->
                    route?.close()
                    // The session outlives this screen and reads the list's metadata all the time.
                    scope.coroutineContext[Job]?.let { runtime?.frames?.cardsStore?.listVisibility?.doNotCount(it) }
                    route = runtime?.let { live -> live.frames.cardRoutes.register(ref.threadId) { card -> acceptHostCard(live, card) } }
                }
            } finally {
                route?.close()
            }
        }
        launch {
            coreClient.workspace.map { resolveLiveThreadRuntime(coreClient) }.distinctUntilChanged().collectLatest { it?.let { live -> reportRefusedAnswers(live) } }
        }
        launch {
            if (!loadLocalCard()) loadLoggedCard()
            coreClient.workspace.map { it.summary() }.distinctUntilChanged().drop(1).collectLatest {
                delay(LOCAL_CARD_DEBOUNCE_MS)
                loadLocalCard()
            }
        }
        launch {
            coreClient.observeThread(threadKey)
                .map { snapshot -> selectLatestTodoItem(snapshot?.items.orEmpty()) }
                .map { item -> item?.let { listOf(it.id, it.runId, it.revision, it.seq?.toString(), it.createdAtEpochMs?.toString()) } }
                .distinctUntilChanged()
                .collectLatest { key -> loadTasks(itemId = key?.get(0), runId = key?.get(1)) }
        }
    }

    // ---- State ----

    internal fun acceptFrame(runtime: LiveGoatCoreClientRuntime, frame: RustNormalizedHostFrame) {
        if (frame.wireType != "card_changed" && frame.wireType != "cards_changed") return
        if (ref.threadId !in frame.rawJson) return
        val root = runCatching { JSONObject(frame.rawJson) }.getOrNull() ?: return
        val cards = root.optJSONArray("cards")
        val candidates = if (cards == null) listOfNotNull(root.optJSONObject("card")) else (0 until cards.length()).mapNotNull(cards::optJSONObject)
        // Newest last. A host republishes a card at the same sequence when only its live fields change.
        candidates.lastOrNull { isThisThread(runtime, it) }?.let { acceptHostCard(runtime, it) }
    }

    private fun acceptHostCard(runtime: LiveGoatCoreClientRuntime, card: JSONObject) {
        if (!isThisThread(runtime, card)) return
        acceptedFrames.incrementAndGet()
        acceptCard(ThreadOperationalCard.parse(card))
    }

    /** Says once that the computer did not take an answer saved for this thread, and loads what is still open. */
    private suspend fun reportRefusedAnswers(runtime: LiveGoatCoreClientRuntime) {
        val key = HostScopedThreadId.format(ref.environmentId, ref.threadId)
        runtime.outboxSync.notices.refused.collect { refused ->
            val mine = refused.filter { it.scopedThreadId == key && runtime.outboxSync.notices.claim(it) }
            if (mine.isEmpty()) return@collect
            onFeedback(mine.last().message)
            runtime.outboxSync.loadThreadPage(key)
        }
    }

    private fun isThisThread(runtime: LiveGoatCoreClientRuntime, card: JSONObject): Boolean {
        if (card.optString("id") != ref.threadId) return false
        val node = card.optJSONObject("machine")?.optString("nodeId")?.trim().orEmpty()
        if (node.isEmpty() || node == ref.environmentId) return true
        return LiveGoatCoreClientProjections.canonicalizeMachineNodeId(
            node, runtime.frames.localNodeIdToEnvironmentIdSnapshot(),
        ) == ref.environmentId
    }

    private fun acceptCard(next: ThreadOperationalCard) {
        _card.value = next
        _pending.update { pending ->
            val runId = pending.persistenceRunId
            val confirmed = when (pending.persistence) {
                ThreadPersistenceStatus.PAUSING -> next.activeRunId != runId
                ThreadPersistenceStatus.RESUMING -> next.persistencePausedRunId != runId
                else -> false
            }
            if (confirmed) pending.copy(persistence = null, persistenceRunId = null) else pending
        }
    }

    /** False when the store does not have this thread. */
    internal suspend fun loadLocalCard(): Boolean {
        val framesBefore = acceptedFrames.get()
        val stored = (if (readStoredCard != null) readStoredCard.invoke() else queryStoredCard()) ?: return false
        val card = ThreadOperationalCard.parse(stored)
        val currentSeq = _card.value?.appliedSeq ?: 0L
        // Live fields change without a new sequence, so at the same one a frame that came during the read is newer.
        if (card.appliedSeq > currentSeq || (card.appliedSeq == currentSeq && acceptedFrames.get() == framesBefore)) acceptCard(card)
        return true
    }

    private suspend fun queryStoredCard(): JSONObject? {
        val runtime = resolveLiveThreadRuntime(coreClient) ?: return null
        val title = coreClient.workspace.value.summary()?.title?.trim().orEmpty()
        return withContext(Dispatchers.IO) {
            listOfNotNull(ref.environmentId, runtime.frames.remoteCardWireNodeId(ref.environmentId)).distinct().firstNotNullOfOrNull { machine ->
                val query = RustRootCardsPageQuery(
                    environmentId = machine, rootOnly = false, archived = null, search = title.ifEmpty { null }, limit = LOCAL_CARD_LIMIT,
                )
                runCatching { runtime.queryRootCardsPage(query) }.getOrNull()?.cards
                    ?.firstOrNull { HostScopedThreadId.parse(it.threadId).threadId == ref.threadId }
                    ?.let { runCatching { JSONObject(it.payload.toString(Charsets.UTF_8)) }.getOrNull() }
            }
        }
    }

    private suspend fun loadLoggedCard() {
        val rpc = coreClient as? LiveViewHostRpc ?: return
        ThreadSyncStore.awaitFirstPage(threadKey, coreClient)
        if (_card.value != null) return
        val params = JSONObject().put("threadId", ref.threadId).put("before", MAX_SAFE_WIRE_INTEGER).put("limit", LOG_PAGE_LIMIT)
        val result = rpc.callThread("read_page", params, clientRequestId = null)
        val logged = (result as? CoreValueResult.Success)?.let { ThreadOperationalCard.parsePage(it.value) } ?: return
        if (_card.value == null) acceptCard(logged)
    }

    private suspend fun loadTasks(itemId: String?, runId: String?) {
        if (itemId == null) {
            _tasks.value = null
            return
        }
        // Hydrate immediately from persisted snapshot facts (`FeedRowFactsStore`) so reloads show steps without waiting on `get_turn_item`.
        hydrateTasksFromFacts(itemId, runId)?.let { cached ->
            _tasks.value = cached
            return
        }
        // Another list replaces this one, so its steps must not stay while the new ones load.
        if (_tasks.value?.itemId != itemId) _tasks.value = null
        ThreadSyncStore.awaitFirstPage(threadKey, coreClient)
        val result = try {
            controls?.getTurnItem(threadKey, itemId, runId)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Throwable) {
            null // The feed row still names the list. The next update loads it again.
        }
        if (result is CoreValueResult.Success) {
            _tasks.value = ThreadTaskList.parse(itemId, runId, FileChangeInlineDiffExtractor.unwrapTurnItemJson(result.value))
        }
    }

    private fun WorkspaceSnapshot.summary(): ThreadSummary? = threads.firstOrNull {
        val scoped = HostScopedThreadId.parse(it.id, it.environmentId)
        scoped.threadId == ref.threadId && scoped.environmentId == ref.environmentId
    }

    private suspend fun LiveViewHostRpc.callThread(method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> {
        val (transport, machine) = DeferredWorkPageHelper.resolveTransportAndMachine(coreClient, ref.environmentId.ifBlank { null })
        machine?.let { params.put("machine", it) }
        return performLiveViewRpc(transport, method, params, clientRequestId)
    }

    // ---- Commands ----

    fun retryProviderWait(runId: String) = launchAction(RETRY) {
        val rpc = coreClient as? LiveViewHostRpc ?: return@launchAction CoreActionResult.Unavailable("This action requires a connected host.")
        val params = JSONObject().put("threadId", ref.threadId).put("expectedRunId", runId)
        when (val result = rpc.callThread("retry_thread", params, "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Success -> CoreActionResult.Accepted
            is CoreValueResult.Failure ->
                if (result.isUnavailable) CoreActionResult.Unavailable(result.message)
                else CoreActionResult.Rejected(result.message, reason = result.errorCode)
        }
    }

    fun askToClearGoal() { _asksToClearGoal.value = true }

    fun keepGoal() { _asksToClearGoal.value = false }

    fun controlGoal(action: GoalControlAction) = launchAction(GOAL) { control { it.goalControl(threadKey, action) } }

    fun controlPersistence(action: PersistenceControlAction, runId: String) {
        if (_pending.value.persistence != null || PERSISTENCE in _pending.value.inFlight) return
        val waiting = if (action == PersistenceControlAction.PAUSE) ThreadPersistenceStatus.PAUSING else ThreadPersistenceStatus.RESUMING
        _pending.update { it.copy(persistence = waiting, persistenceRunId = runId) }
        persistenceTimeout?.cancel()
        persistenceTimeout = scope.launch {
            delay(confirmTimeoutMs)
            if (clearPersistence(waiting, runId)) onFeedback(ThreadOperationalCopy.noConfirmation())
        }
        launchAction(PERSISTENCE, onRefused = { clearPersistence(waiting, runId) }) {
            control { it.persistenceControl(threadKey, action, runId) }
        }
    }

    private fun clearPersistence(status: ThreadPersistenceStatus, runId: String): Boolean {
        val before = _pending.value
        if (before.persistence != status || before.persistenceRunId != runId) return false
        _pending.update { it.copy(persistence = null, persistenceRunId = null) }
        return true
    }

    /** Resume in the thread menu. The queue has its own command in [ThreadControlCoordinator.resumeQueue]. */
    fun resume(target: ThreadResumeTarget) {
        when (target) {
            ThreadResumeTarget.QUEUE -> Unit
            ThreadResumeTarget.PAUSED_RUN ->
                _card.value?.persistencePausedRunId?.let { controlPersistence(PersistenceControlAction.RESUME, it) }
            // resume_queue starts nothing on an empty queue, so a stopped run continues with a message, as in RN.
            ThreadResumeTarget.INTERRUPTED_RUN -> launchAction(RESUME) {
                coreClient.sendMessageWithOptions(threadKey, CONTINUE_PROMPT, ComposerSelection(), emptyList())
            }
        }
    }

    /** This thread's own turn runs. A stop of its background work must not end that. */
    private fun isOwnTurnRunning(): Boolean =
        _card.value?.activeRunId != null || coreClient.observeThread(threadKey).value?.isStreaming == true

    /** Stops [agents] one by one. The turn that started them goes on. */
    fun stopAgents(agents: List<SubagentEntry>) {
        val targets = agents.filter(::canStopAgentSheetEntry).filterNot { it.id in _pending.value.stoppingAgentIds }
        if (targets.isEmpty()) return
        val ids = targets.mapTo(HashSet()) { it.id }
        _pending.update { it.copy(stoppingAgentIds = it.stoppingAgentIds + ids) }
        agentsTimeout?.cancel()
        agentsTimeout = scope.launch {
            delay(stopRetryAfterMs)
            _pending.update { it.copy(stoppingAgentIds = emptySet()) }
        }
        scope.launch {
            val refused = targets.mapNotNull { agent ->
                val problem = try {
                    stopAgent(agent)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    ""
                } ?: return@mapNotNull null
                _pending.update { it.copy(stoppingAgentIds = it.stoppingAgentIds - agent.id) }
                agent.label.trim().ifEmpty { agent.id } + if (problem.isBlank()) "" else " ($problem)"
            }
            if (refused.isNotEmpty()) onFeedback(ThreadOperationalCopy.couldNotStop(refused))
        }
    }

    /** Why the agent keeps running, or null. */
    private suspend fun stopAgent(agent: SubagentEntry): String? {
        nativeStopTarget(agent)?.let { native -> return stopNativeAgent(coreClient, threadKey, native)?.let { it.message.orEmpty() } }
        val child = agent.childThreadId?.takeIf(String::isNotBlank) ?: return ""
        return actionResultError(coreClient.stopThreadRun(coreClient.threadKey(agent.childEnvironmentId?.ifBlank { null } ?: ref.environmentId, child)))
    }

    /**
     * Stops the thread, whose own stop covers its processes, and every running child. An idle thread's stop does not
     * reach its children (RN backgroundStopThreadIds, web threadComposerBanners.ts). A turn that began meanwhile is left alone, and so are the thread's commands without [endsCommands].
     * The thread goes first: a child that ends wakes it, and a stop after that would end the new turn.
     */
    fun stopBackgroundWork(tasks: List<ThreadBackgroundTask>, endsCommands: Boolean = true) {
        if (tasks.isEmpty() || _pending.value.stoppingTaskIds.isNotEmpty() || STOP_BACKGROUND in _pending.value.inFlight) return
        val ids = tasks.mapTo(HashSet()) { it.id }
        _pending.update { it.copy(stoppingTaskIds = ids) }
        stopTimeout?.cancel()
        stopTimeout = scope.launch {
            delay(stopRetryAfterMs)
            _pending.update { it.copy(stoppingTaskIds = emptySet()) }
        }
        launchAction(STOP_BACKGROUND, onRefused = { _pending.update { it.copy(stoppingTaskIds = emptySet()) } }) {
            val targets = listOfNotNull((threadKey to ThreadOperationalCopy.thisThread()).takeIf { endsCommands && !isOwnTurnRunning() }) +
                tasks.mapNotNull { task -> task.childThreadKey?.let { it to (task.label ?: it) } }.distinct()
            val refused = targets.mapNotNull { (key, name) ->
                actionResultError(coreClient.stopThreadRun(key))?.let { reason -> "$name ($reason)" }
            }
            if (refused.isEmpty()) CoreActionResult.Accepted
            else CoreActionResult.Rejected(ThreadOperationalCopy.couldNotStop(refused))
        }
    }

    private suspend fun control(call: suspend (ThreadControlOperationsClient) -> CoreActionResult): CoreActionResult =
        controls?.let { call(it) } ?: CoreActionResult.Unavailable("This host does not support this thread action.")

    private fun launchAction(id: String, onRefused: () -> Unit = {}, call: suspend () -> CoreActionResult) {
        if (id in _pending.value.inFlight) return
        _pending.update { it.copy(inFlight = it.inFlight + id) }
        scope.launch {
            try {
                val result = try {
                    call()
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Throwable) {
                    CoreActionResult.Rejected("Action could not be completed.")
                }
                if (result != CoreActionResult.Accepted) {
                    if (result !is CoreActionResult.QueuedOffline) onRefused()
                    ComposerCopy.formatActionError(result)?.let(onFeedback)
                }
            } finally {
                _pending.update { it.copy(inFlight = it.inFlight - id) }
            }
        }
    }

    companion object {
        const val RETRY = "retry"
        const val GOAL = "goal"
        const val PERSISTENCE = "persistence"
        const val RESUME = "resume"
        const val STOP_BACKGROUND = "stop-background"
        const val CONTINUE_PROMPT = "Continue where you left off."
        private const val CONFIRM_TIMEOUT_MS = 15_000L
        private const val STOP_RETRY_AFTER_MS = 10_000L
        private const val LOCAL_CARD_DEBOUNCE_MS = 250L
        private const val LOCAL_CARD_LIMIT = 60
        private const val LOG_PAGE_LIMIT = 200
    }
}

internal fun selectLatestTodoItem(items: List<si.goat.mobile.features.threads.ThreadFeedItem>): si.goat.mobile.features.threads.ThreadFeedItem? =
    // `snapshot.items` is stored newest-first (`LiveGoatCoreClientFeedParser.kt:216-244`), so `firstOrNull` picks the latest `todo_list`.
    items.firstOrNull { it.toolCall?.itemType == "todo_list" }

internal fun hydrateTasksFromFacts(itemId: String, runId: String?): ThreadTaskList? {
    val cachedSteps = si.goat.mobile.core.rpc.FeedRowFactsStore.of(itemId)?.planSteps.orEmpty()
    if (cachedSteps.isEmpty()) return null
    return ThreadTaskList(
        itemId = itemId,
        runId = runId,
        steps = cachedSteps.mapIndexed { idx, step ->
            ThreadTaskStep(
                id = "${step.text}:$idx",
                text = step.text,
                status = when (step.status) {
                    si.goat.mobile.core.rpc.FeedPlanStepStatus.COMPLETED -> ThreadTaskStatus.COMPLETED
                    si.goat.mobile.core.rpc.FeedPlanStepStatus.RUNNING -> ThreadTaskStatus.RUNNING
                    si.goat.mobile.core.rpc.FeedPlanStepStatus.PENDING -> ThreadTaskStatus.PENDING
                },
            )
        },
    )
}

/**
 * Whether the host that runs [threadKey] says it can force stop (RN ThreadDetailScreen.tsx canForceStop), so a message
 * may promise it. A thread on another machine cannot. Without a live client nothing is known, and the promise stays.
 */
internal fun threadForceStopAdvertised(coreClient: GoatCoreClient, threadKey: String): Boolean {
    val runtime = resolveLiveThreadRuntime(coreClient) ?: return true
    val environmentId = HostScopedThreadId.parse(threadKey).environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
    val (transport, machine) = runtime.resolveTransportAndMachine(environmentId)
    return machine == null && runtime.frames.hostSupportsCapability(transport ?: environmentId, "threadForceStop")
}
