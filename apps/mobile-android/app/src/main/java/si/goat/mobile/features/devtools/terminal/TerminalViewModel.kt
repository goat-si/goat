package si.goat.mobile.features.devtools.terminal

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.devtools.LiveTerminalStreamClient
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalSnapshot
import si.goat.mobile.navigation.GoatTerminalTarget

class TerminalViewModel(
    private val threadId: String? = null,
    coreClient: GoatCoreClient,
    private val scope: CoroutineScope? = null,
    private val environmentId: String? = null,
    private val terminalTarget: GoatTerminalTarget? = null,
) : ViewModel() {

    private sealed interface SessionOp {
        val sessionId: String
        val clientEpoch: Long

        data class SendInput(
            override val sessionId: String,
            override val clientEpoch: Long,
            val payload: String,
            val restoreDraftOnFailure: String? = null,
        ) : SessionOp

        data class ClearScrollback(
            override val sessionId: String,
            override val clientEpoch: Long,
        ) : SessionOp

        data class Reconnect(
            override val sessionId: String,
            override val clientEpoch: Long,
        ) : SessionOp
    }

    private data class ActiveSubscription(
        val sessionId: String,
        val environmentId: String?,
        val subId: String,
    )

    @Volatile
    private var activeClient: GoatCoreClient = coreClient

    private var clientEpoch = 1L

    private val activeScope: CoroutineScope
        get() = scope ?: viewModelScope

    private val _uiState = MutableStateFlow(TerminalUiState())
    val uiState: StateFlow<TerminalUiState> = _uiState.asStateFlow()

    private var loadGeneration = 0L
    private val opQueue = ArrayDeque<SessionOp>()
    private val pausedFailedBySession = mutableMapOf<String, MutableList<SessionOp.SendInput>>()
    private val closedSessionIds = mutableSetOf<String>()
    private var opDrainJob: Job? = null
    private var streamObserveJob: Job? = null
    private var observedSessionId: String? = null
    private var activeSubscription: ActiveSubscription? = null
    private var resizeJob: Job? = null
    private var lastRequestedResize: Triple<String, Int, Int>? = null
    private var didApplyInitialTarget = false

    private fun resolvedThreadKey(): String? {
        val raw = threadId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        val parsed = HostScopedThreadId.parse(raw)
        if (parsed.threadId.isBlank()) return null
        val env = environmentId?.trim()?.takeIf { it.isNotEmpty() } ?: parsed.environmentId
        return if (env.isNotBlank()) activeClient.threadKey(env, parsed.threadId) else parsed.threadId
    }

    private fun resolvedEnvironmentId(session: TerminalSessionItem? = null): String? =
        session?.environmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: environmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: threadId?.let { HostScopedThreadId.parse(it).environmentId.takeIf { env -> env.isNotBlank() } }
            ?: activeClient.workspace.value.hosts.firstOrNull { it.isActive }?.id

    private fun resolveTransportAndMachine(targetEnv: String?): Pair<String?, JSONObject?> {
        val target = targetEnv?.trim().orEmpty()
        if (target.isEmpty()) return null to null
        val catalogEnv = activeClient.newTaskCatalog.value.environments.firstOrNull { it.environmentId == target }
        val fleet = catalogEnv?.fleet
        if (fleet != null && fleet.transportEnvironmentId.isNotBlank() && fleet.transportEnvironmentId != target) {
            val machine = JSONObject()
                .put("nodeId", target)
                .put("name", catalogEnv.label.ifBlank { target })
            return fleet.transportEnvironmentId to machine
        }
        val remoteMachinesMap = (activeClient as? GoatRemoteMachinesSource)?.remoteMachines?.value.orEmpty()
        val peerDisplayName = remoteMachinesMap[target]
        if (!peerDisplayName.isNullOrBlank()) {
            val transportHub = (activeClient as? FleetHubClient)?.fleetHubId?.value
                ?.takeIf { it.isNotBlank() && it != target && it !in remoteMachinesMap }
                ?: activeClient.workspace.value.hosts
                    .firstOrNull { it.isActive && it.id != target && it.id !in remoteMachinesMap }?.id
                ?: activeClient.workspace.value.hosts
                    .firstOrNull { it.isOnline && it.id != target && it.id !in remoteMachinesMap }?.id
            return transportHub to JSONObject().put("nodeId", target).put("name", peerDisplayName)
        }
        return target to null
    }

    private fun unsubscribeActiveSubscription(client: GoatCoreClient = activeClient) {
        val sub = activeSubscription ?: return
        activeSubscription = null
        (client as? LiveViewHostRpc)?.unsubscribeLiveViewTopic(sub.environmentId, sub.subId)
    }

    /**
     * Binds the active client. On a genuine client replacement (`client !== activeClient`),
     * unsubscribes any live terminal stream and invalidates queued work belonging to the previous
     * client so commands never cross client boundaries.
     */
    internal fun attachClient(client: GoatCoreClient) {
        if (client === activeClient) return
        val previousClient = activeClient
        unsubscribeActiveSubscription(previousClient)
        activeClient = client
        clientEpoch += 1L
        opQueue.clear()
        pausedFailedBySession.clear()
        closedSessionIds.clear()
        opDrainJob?.cancel()
        opDrainJob = null
        streamObserveJob?.cancel()
        streamObserveJob = null
        observedSessionId = null
        resizeJob?.cancel()
        resizeJob = null
        lastRequestedResize = null
        _uiState.update {
            it.copy(
                isSendingInput = false,
                isReconnecting = false,
                failedQueuedInputsBySession = emptyMap(),
                failedQueueErrorBySession = emptyMap(),
            )
        }
    }

    fun load() {
        val effectiveThreadKey = resolvedThreadKey()
        if (effectiveThreadKey == null) {
            _uiState.update {
                it.copy(
                    loadState = TerminalLoadState.Failed("Open a thread to connect a terminal session."),
                    bannerMessage = null,
                    bannerIsError = false,
                )
            }
            return
        }
        val gen = ++loadGeneration
        val epoch = clientEpoch
        val client = activeClient
        _uiState.update { it.copy(loadState = TerminalLoadState.Loading, bannerMessage = null, bannerIsError = false) }
        activeScope.launch {
            when (val res = client.loadTerminalSnapshot(effectiveThreadKey)) {
                is CoreValueResult.Failure -> {
                    if (gen != loadGeneration || epoch != clientEpoch) return@launch
                    _uiState.update { it.copy(loadState = TerminalLoadState.Failed(res.message)) }
                }
                is CoreValueResult.Success -> {
                    if (gen != loadGeneration || epoch != clientEpoch) return@launch
                    val clamped = clampedSnapshot(res.value)
                    closedSessionIds.removeAll(clamped.sessions.map { it.sessionId }.toSet())
                    val target = if (!didApplyInitialTarget) terminalTarget else null
                    didApplyInitialTarget = true

                    if (target is GoatTerminalTarget.ProjectScript && clamped.sessions.isEmpty()) {
                        _uiState.update { it.copy(loadState = TerminalLoadState.Loaded(clamped)) }
                        createSession(title = target.scriptId)
                        return@launch
                    }

                    val requestedExistingId = (target as? GoatTerminalTarget.Existing)?.terminalId
                        ?.takeIf { it.isNotBlank() }
                    val activeId = when {
                        requestedExistingId != null && clamped.sessions.any { it.sessionId == requestedExistingId } ->
                            requestedExistingId
                        clamped.activeSessionId != null && clamped.sessions.any { it.sessionId == clamped.activeSessionId } ->
                            clamped.activeSessionId
                        else -> clamped.sessions.firstOrNull()?.sessionId
                    }
                    val resolvedSnapshot = clamped.copy(activeSessionId = activeId)
                    _uiState.update { current ->
                        val restoredDraft = activeId?.let { current.draftsBySession[it] } ?: current.commandInput
                        current.copy(
                            loadState = TerminalLoadState.Loaded(resolvedSnapshot),
                            commandInput = restoredDraft,
                        )
                    }
                    if (activeId != null) {
                        observeLiveSession(client, activeId, epoch, subscribeOnHost = true)
                    } else if (requestedExistingId != null) {
                        selectSession(requestedExistingId)
                    }
                }
            }
        }
    }

    fun selectSession(sessionId: String) {
        val gen = ++loadGeneration
        val epoch = clientEpoch
        val client = activeClient
        _uiState.update { current ->
            val prevId = current.activeSession?.sessionId
            val updatedDrafts = if (prevId != null) {
                current.draftsBySession + (prevId to current.commandInput)
            } else {
                current.draftsBySession
            }
            current.copy(
                draftsBySession = updatedDrafts,
                bannerMessage = null,
                bannerIsError = false,
                ctrlModifierActive = false,
            )
        }
        val currentSnapshot = _uiState.value.snapshot
        if (client is LiveViewHostRpc &&
            currentSnapshot != null &&
            currentSnapshot.sessions.any { it.sessionId == sessionId }
        ) {
            _uiState.update { current ->
                val snap = current.snapshot ?: return@update current
                val nextDraft = current.draftsBySession[sessionId].orEmpty()
                current.copy(
                    loadState = TerminalLoadState.Loaded(
                        snap.copy(
                            revision = snap.revision + 1L,
                            activeSessionId = sessionId,
                        ),
                    ),
                    commandInput = nextDraft,
                )
            }
            observeLiveSession(client, sessionId, epoch, subscribeOnHost = true, forceResubscribe = true)
            return
        }
        activeScope.launch {
            when (val res = client.selectTerminalSession(sessionId)) {
                is CoreValueResult.Failure -> {
                    if (gen != loadGeneration || epoch != clientEpoch) return@launch
                    _uiState.update { it.copy(bannerMessage = res.message, bannerIsError = true) }
                }
                is CoreValueResult.Success -> {
                    if (gen != loadGeneration || epoch != clientEpoch) return@launch
                    val clamped = clampedSnapshot(res.value)
                    var resolvedActiveId: String? = null
                    _uiState.update { current ->
                        val existingSessions = current.snapshot?.sessions.orEmpty()
                        val mergedSnapshot = if (clamped.sessions.isEmpty() && existingSessions.isNotEmpty()) {
                            clamped.copy(
                                activeSessionId = clamped.activeSessionId ?: sessionId,
                                sessions = existingSessions,
                            )
                        } else {
                            clamped.copy(activeSessionId = sessionId.takeIf { id -> clamped.sessions.any { it.sessionId == id } } ?: clamped.activeSessionId)
                        }
                        val nextActiveId = mergedSnapshot.activeSessionId ?: mergedSnapshot.sessions.firstOrNull()?.sessionId
                        resolvedActiveId = nextActiveId
                        val nextDraft = nextActiveId?.let { current.draftsBySession[it] }.orEmpty()
                        current.copy(
                            loadState = TerminalLoadState.Loaded(mergedSnapshot),
                            commandInput = nextDraft,
                        )
                    }
                    resolvedActiveId?.let { observeLiveSession(client, it, epoch, subscribeOnHost = false) }
                }
            }
        }
    }

    fun createSession(cwd: String? = null, title: String? = null) {
        val effectiveThreadKey = resolvedThreadKey()
        if (effectiveThreadKey == null) {
            _uiState.update {
                it.copy(
                    bannerMessage = "Open a thread to start a terminal session.",
                    bannerIsError = true,
                )
            }
            return
        }
        val gen = ++loadGeneration
        val epoch = clientEpoch
        val client = activeClient
        _uiState.update { current ->
            val prevId = current.activeSession?.sessionId
            val updatedDrafts = if (prevId != null) {
                current.draftsBySession + (prevId to current.commandInput)
            } else {
                current.draftsBySession
            }
            current.copy(
                draftsBySession = updatedDrafts,
                bannerMessage = null,
                bannerIsError = false,
            )
        }
        activeScope.launch {
            when (val created = client.createTerminalSession(effectiveThreadKey, cwd, title)) {
                is CoreValueResult.Failure -> {
                    if (gen != loadGeneration || epoch != clientEpoch) return@launch
                    _uiState.update { it.copy(bannerMessage = created.message, bannerIsError = true) }
                }
                is CoreValueResult.Success -> {
                    val createdSession = clampedSession(created.value)
                    closedSessionIds.remove(createdSession.sessionId)
                    when (val snap = client.loadTerminalSnapshot(effectiveThreadKey)) {
                        is CoreValueResult.Failure -> {
                            if (gen != loadGeneration || epoch != clientEpoch) return@launch
                            // Still show the created session if list refresh transiently failed.
                            _uiState.update { current ->
                                val existing = current.snapshot?.sessions.orEmpty()
                                val merged = if (existing.any { it.sessionId == createdSession.sessionId }) {
                                    existing
                                } else {
                                    existing + createdSession
                                }
                                current.copy(
                                    loadState = TerminalLoadState.Loaded(
                                        TerminalSnapshot(
                                            revision = (current.snapshot?.revision ?: 0L) + 1L,
                                            activeSessionId = createdSession.sessionId,
                                            sessions = merged,
                                        ),
                                    ),
                                    commandInput = current.draftsBySession[createdSession.sessionId].orEmpty(),
                                )
                            }
                            observeLiveSession(client, createdSession.sessionId, epoch, subscribeOnHost = true, forceResubscribe = true)
                        }
                        is CoreValueResult.Success -> {
                            if (gen != loadGeneration || epoch != clientEpoch) return@launch
                            val clamped = clampedSnapshot(snap.value)
                            val sessionsWithCreated = if (clamped.sessions.any { it.sessionId == createdSession.sessionId }) {
                                clamped.sessions
                            } else {
                                clamped.sessions + createdSession
                            }
                            val nextActiveId = createdSession.sessionId
                            val nextSnap = clamped.copy(
                                activeSessionId = nextActiveId,
                                sessions = sessionsWithCreated,
                            )
                            _uiState.update { current ->
                                current.copy(
                                    loadState = TerminalLoadState.Loaded(nextSnap),
                                    commandInput = current.draftsBySession[nextActiveId].orEmpty(),
                                )
                            }
                            observeLiveSession(client, nextActiveId, epoch, subscribeOnHost = true, forceResubscribe = true)
                        }
                    }
                }
            }
        }
    }

    fun toggleCtrlModifier() {
        _uiState.update { it.copy(ctrlModifierActive = !it.ctrlModifierActive) }
    }

    fun toggleSoftWrap() {
        _uiState.update { it.copy(softWrapEnabled = !it.softWrapEnabled) }
    }

    fun toggleBrowseMode() {
        _uiState.update {
            val nextBrowse = !it.browseMode
            it.copy(
                browseMode = nextBrowse,
                ctrlModifierActive = if (nextBrowse) false else it.ctrlModifierActive,
            )
        }
    }

    fun exitBrowseMode() {
        _uiState.update { it.copy(browseMode = false) }
    }

    fun consumeScrollToBottom() {
        _uiState.update { it.copy(pendingScrollToBottomSessionId = null) }
    }

    fun resizeActiveSession(cols: Int, rows: Int) {
        val clampedCols = cols.coerceIn(20, 500)
        val clampedRows = rows.coerceIn(5, 200)
        val state = _uiState.value
        val session = state.activeSession ?: return
        val client = activeClient as? LiveTerminalStreamClient ?: return
        val key = Triple(session.sessionId, clampedCols, clampedRows)
        if (lastRequestedResize == key) return
        if (session.dimensions.cols == clampedCols && session.dimensions.rows == clampedRows) {
            lastRequestedResize = key
            return
        }
        lastRequestedResize = key
        val debounceMs = state.snapshot?.resizeDebounceMs?.coerceAtLeast(0L) ?: 0L
        val epoch = clientEpoch
        val sessionId = session.sessionId
        val resolvedThreadId = session.threadId.ifBlank { resolvedThreadKey() }
        resizeJob?.cancel()
        resizeJob = activeScope.launch {
            if (debounceMs > 0L) delay(debounceMs)
            if (epoch != clientEpoch || sessionId in closedSessionIds) return@launch
            val res = executeSafeOp {
                client.resizeTerminalSession(sessionId, clampedCols, clampedRows, resolvedThreadId)
            }
            if (epoch != clientEpoch || sessionId in closedSessionIds) return@launch
            if (res is CoreValueResult.Success) {
                val updated = _uiState.value.sessions.firstOrNull { it.sessionId == sessionId }
                if (updated != null && updated.dimensions != res.value) {
                    replaceSession(updated.copy(dimensions = res.value))
                }
            }
        }
    }

    private fun observeLiveSession(
        client: GoatCoreClient,
        sessionId: String,
        epoch: Long,
        subscribeOnHost: Boolean,
        forceResubscribe: Boolean = false,
    ) {
        val streamClient = client as? LiveTerminalStreamClient ?: return
        if (!forceResubscribe && observedSessionId == sessionId && streamObserveJob?.isActive == true) return
        if (observedSessionId != sessionId || forceResubscribe) {
            unsubscribeActiveSubscription(client)
        }
        observedSessionId = sessionId
        streamObserveJob?.cancel()
        streamObserveJob = activeScope.launch {
            if (subscribeOnHost) {
                val liveRpc = client as? LiveViewHostRpc
                val session = _uiState.value.sessions.firstOrNull { it.sessionId == sessionId }
                val targetEnv = resolvedEnvironmentId(session)
                val rawTid = session?.threadId?.takeIf { it.isNotBlank() }
                    ?: threadId?.let { HostScopedThreadId.parse(it).threadId }?.takeIf { it.isNotBlank() }
                if (liveRpc != null) {
                    val (transportEnv, machineRef) = resolveTransportAndMachine(targetEnv)
                    val params = JSONObject().apply {
                        put("terminalId", sessionId)
                        put("cols", (session?.dimensions?.cols ?: 80).coerceIn(20, 500))
                        put("rows", (session?.dimensions?.rows ?: 24).coerceIn(5, 200))
                        put("resizeNotifications", true)
                        rawTid?.let { put("threadId", it) }
                        machineRef?.let { put("machine", it) }
                    }
                    val subId = runCatching {
                        liveRpc.subscribeLiveViewTopicWithId(
                            scopeId = "terminal:$sessionId",
                            environmentId = transportEnv,
                            topic = LiveGoatCoreClientDevSurfaces.TOPIC_SUBSCRIBE_TERMINAL,
                            params = params,
                        )
                    }.getOrNull()
                    if (!subId.isNullOrBlank()) {
                        activeSubscription = ActiveSubscription(sessionId, transportEnv, subId)
                    } else {
                        runCatching { client.selectTerminalSession(sessionId) }
                    }
                } else {
                    runCatching { client.selectTerminalSession(sessionId) }
                }
            }
            streamClient.observeTerminalSession(sessionId)
                .filterNotNull()
                .collect { liveItem ->
                    if (epoch != clientEpoch || liveItem.sessionId in closedSessionIds) return@collect
                    replaceSession(liveItem)
                }
        }
    }

    fun dismissBanner() {
        _uiState.update { it.copy(bannerMessage = null, bannerIsError = false) }
    }

    fun updateCommandInput(text: String) {
        val state = _uiState.value
        val activeId = state.activeSession?.sessionId
        if (state.ctrlModifierActive && state.commandInput.isEmpty() && text.length == 1) {
            val encoded = TerminalControlSequence.encodeCtrl(text[0])
            val session = state.activeSession
            if (encoded != null && session != null && session.status.isInteractive) {
                _uiState.update { current ->
                    current.copy(
                        commandInput = "",
                        draftsBySession = current.draftsBySession + (session.sessionId to ""),
                        ctrlModifierActive = false,
                        pendingScrollToBottomSessionId = session.sessionId,
                    )
                }
                enqueueSendInput(session.sessionId, encoded)
                return
            }
            _uiState.update { current ->
                current.copy(
                    ctrlModifierActive = false,
                    commandInput = text,
                    draftsBySession = if (activeId != null) current.draftsBySession + (activeId to text) else current.draftsBySession,
                )
            }
            return
        }
        _uiState.update { current ->
            current.copy(
                commandInput = text,
                draftsBySession = if (activeId != null) current.draftsBySession + (activeId to text) else current.draftsBySession,
            )
        }
    }

    fun submitCommand() {
        val state = _uiState.value
        val session = state.activeSession ?: return
        if (!session.status.isInteractive) return

        val raw = state.commandInput
        val trimmed = raw.trim()
        val payload = when {
            state.ctrlModifierActive && trimmed.length == 1 -> {
                TerminalControlSequence.encodeCtrl(trimmed[0]) ?: "$trimmed\r"
            }
            trimmed.isEmpty() -> "\r"
            else -> {
                val normalized = trimmed.replace("\r\n", "\r").replace('\n', '\r')
                if (normalized.endsWith('\r')) normalized else "$normalized\r"
            }
        }
        val restoreDraft = if (trimmed.isEmpty()) null else raw

        _uiState.update { current ->
            current.copy(
                commandInput = "",
                draftsBySession = current.draftsBySession + (session.sessionId to ""),
                ctrlModifierActive = false,
                bannerMessage = null,
                bannerIsError = false,
                pendingScrollToBottomSessionId = session.sessionId,
            )
        }
        enqueueSendInput(session.sessionId, payload, restoreDraftOnFailure = restoreDraft)
    }

    fun sendQuickKey(key: TerminalQuickKey) {
        val session = _uiState.value.activeSession ?: return
        if (!session.status.isInteractive) return
        _uiState.update {
            it.copy(
                ctrlModifierActive = false,
                bannerMessage = null,
                bannerIsError = false,
                pendingScrollToBottomSessionId = session.sessionId,
            )
        }
        enqueueSendInput(session.sessionId, key.sequence)
    }

    /**
     * Re-enqueues all preserved failed/paused inputs for the active session in exact FIFO order.
     */
    fun retryFailedInputs() {
        val session = _uiState.value.activeSession ?: return
        val paused = pausedFailedBySession.remove(session.sessionId) ?: return
        if (paused.isEmpty()) return
        val epoch = clientEpoch
        for (item in paused) {
            opQueue.addLast(item.copy(clientEpoch = epoch))
        }
        _uiState.update { current ->
            current.copy(
                failedQueuedInputsBySession = current.failedQueuedInputsBySession - session.sessionId,
                failedQueueErrorBySession = current.failedQueueErrorBySession - session.sessionId,
                pendingScrollToBottomSessionId = session.sessionId,
            )
        }
        ensureDrainRunning()
    }

    /**
     * Explicitly discards preserved failed/paused inputs for the active session.
     */
    fun discardFailedInputs() {
        val session = _uiState.value.activeSession ?: return
        pausedFailedBySession.remove(session.sessionId)
        _uiState.update { current ->
            current.copy(
                failedQueuedInputsBySession = current.failedQueuedInputsBySession - session.sessionId,
                failedQueueErrorBySession = current.failedQueueErrorBySession - session.sessionId,
            )
        }
    }

    fun copyActiveSessionOutput(): String? {
        val session = _uiState.value.activeSession ?: return null
        val plain = session.outputLines.joinToString("\n") { TerminalAnsiParser.stripAnsi(it.text) }
        _uiState.update {
            it.copy(
                bannerMessage = "Copied ${session.outputLines.size} line(s) from ${session.metadata.title}.",
                bannerIsError = false,
            )
        }
        return plain
    }

    fun clearScrollback() {
        val session = _uiState.value.activeSession ?: return
        _uiState.update { it.copy(bannerMessage = null, bannerIsError = false) }
        opQueue.addLast(SessionOp.ClearScrollback(session.sessionId, clientEpoch))
        ensureDrainRunning()
    }

    fun reconnectActiveSession() {
        val state = _uiState.value
        val session = state.activeSession ?: return
        if (state.isReconnecting) return
        _uiState.update { it.copy(isReconnecting = true, bannerMessage = null, bannerIsError = false) }
        opQueue.addLast(SessionOp.Reconnect(session.sessionId, clientEpoch))
        ensureDrainRunning()
    }

    fun requestKillActiveSession() {
        _uiState.update { it.copy(pendingKillSessionId = it.activeSession?.sessionId) }
    }

    fun cancelKillSession() {
        _uiState.update { it.copy(pendingKillSessionId = null) }
    }

    fun confirmKillSession() {
        val targetId = _uiState.value.pendingKillSessionId ?: return
        val gen = ++loadGeneration
        val epoch = clientEpoch
        val client = activeClient
        // Defer destructive cleanup of queued/paused inputs until the host confirms session closure.
        _uiState.update { it.copy(pendingKillSessionId = null, bannerMessage = null, bannerIsError = false) }
        activeScope.launch {
            when (val res = client.closeTerminalSession(targetId)) {
                is CoreValueResult.Failure -> {
                    if (gen != loadGeneration || epoch != clientEpoch) return@launch
                    _uiState.update { it.copy(bannerMessage = res.message, bannerIsError = true) }
                }
                is CoreValueResult.Success -> {
                    if (gen != loadGeneration || epoch != clientEpoch) return@launch
                    if (observedSessionId == targetId) {
                        unsubscribeActiveSubscription(client)
                        streamObserveJob?.cancel()
                        streamObserveJob = null
                        observedSessionId = null
                    }
                    closedSessionIds.add(targetId)
                    opQueue.removeAll { it.sessionId == targetId }
                    pausedFailedBySession.remove(targetId)
                    val clamped = clampedSnapshot(res.value)
                    val nextActiveId = clamped.activeSessionId ?: clamped.sessions.firstOrNull()?.sessionId
                    _uiState.update { current ->
                        current.copy(
                            loadState = TerminalLoadState.Loaded(clamped),
                            commandInput = nextActiveId?.let { current.draftsBySession[it] }.orEmpty(),
                            draftsBySession = current.draftsBySession - targetId,
                            failedQueuedInputsBySession = current.failedQueuedInputsBySession - targetId,
                            failedQueueErrorBySession = current.failedQueueErrorBySession - targetId,
                            bannerMessage = "Closed terminal session.",
                            bannerIsError = false,
                        )
                    }
                    if (nextActiveId != null) {
                        observeLiveSession(client, nextActiveId, epoch, subscribeOnHost = true)
                    }
                }
            }
        }
    }

    private fun enqueueSendInput(
        sessionId: String,
        payload: String,
        restoreDraftOnFailure: String? = null,
    ) {
        val chunks = LiveGoatCoreClientDevSurfaces.chunkTerminalInputUtf16(payload)
            .filter { it.isNotEmpty() }
        if (chunks.isEmpty()) return
        val items = chunks.mapIndexed { index, chunk ->
            SessionOp.SendInput(
                sessionId = sessionId,
                clientEpoch = clientEpoch,
                payload = chunk,
                restoreDraftOnFailure = if (index == 0) restoreDraftOnFailure else null,
            )
        }
        val existingPaused = pausedFailedBySession[sessionId]
        if (existingPaused != null && existingPaused.isNotEmpty()) {
            existingPaused.addAll(items)
            _uiState.update { current ->
                current.copy(
                    failedQueuedInputsBySession = current.failedQueuedInputsBySession + (sessionId to existingPaused.size),
                )
            }
            return
        }
        for (item in items) opQueue.addLast(item)
        ensureDrainRunning()
    }

    /**
     * Single serialized FIFO consumer for all per-session terminal mutations (SendInput,
     * ClearScrollback, Reconnect), eliminating out-of-order send/clear overwrites and ensuring
     * `isSendingInput` always settles to `false` when the drain exits.
     */
    private fun ensureDrainRunning() {
        if (opDrainJob?.isActive == true) return
        if (opQueue.isEmpty()) {
            _uiState.update { it.copy(isSendingInput = false) }
            return
        }
        val hasSend = opQueue.any { it is SessionOp.SendInput }
        if (hasSend) {
            _uiState.update { it.copy(isSendingInput = true) }
        }
        opDrainJob = activeScope.launch {
            try {
                while (opQueue.isNotEmpty()) {
                    val op = opQueue.removeFirst()
                    if (op.clientEpoch != clientEpoch || op.sessionId in closedSessionIds) {
                        if (op is SessionOp.Reconnect) {
                            _uiState.update { it.copy(isReconnecting = false) }
                        }
                        continue
                    }
                    val client = activeClient
                    val opEpoch = op.clientEpoch
                    when (op) {
                        is SessionOp.SendInput -> {
                            _uiState.update { it.copy(isSendingInput = true) }
                            val result = executeSafeOp {
                                client.sendTerminalInput(op.sessionId, op.payload)
                            }
                            if (opEpoch != clientEpoch || op.sessionId in closedSessionIds) continue
                            when (result) {
                                is CoreValueResult.Failure -> handleSendFailure(op, result.message)
                                is CoreValueResult.Success -> replaceSession(result.value)
                            }
                        }
                        is SessionOp.ClearScrollback -> {
                            val result = executeSafeOp {
                                client.clearTerminalScrollback(op.sessionId)
                            }
                            if (opEpoch != clientEpoch || op.sessionId in closedSessionIds) continue
                            when (result) {
                                is CoreValueResult.Failure -> _uiState.update {
                                    it.copy(bannerMessage = result.message, bannerIsError = true)
                                }
                                is CoreValueResult.Success -> {
                                    replaceSession(result.value)
                                    _uiState.update {
                                        it.copy(
                                            bannerMessage = "Cleared scrollback for ${result.value.metadata.title}.",
                                            bannerIsError = false,
                                        )
                                    }
                                }
                            }
                        }
                        is SessionOp.Reconnect -> {
                            val result = executeSafeOp {
                                client.reconnectTerminalSession(op.sessionId)
                            }
                            if (opEpoch != clientEpoch || op.sessionId in closedSessionIds) {
                                _uiState.update { it.copy(isReconnecting = false) }
                                continue
                            }
                            when (result) {
                                is CoreValueResult.Failure -> _uiState.update {
                                    it.copy(isReconnecting = false, bannerMessage = result.message, bannerIsError = true)
                                }
                                is CoreValueResult.Success -> {
                                    val restarted = result.value
                                    replaceSessionAfterReconnect(oldSessionId = op.sessionId, restarted = restarted)
                                    _uiState.update {
                                        it.copy(
                                            isReconnecting = false,
                                            bannerMessage = "Reconnected ${restarted.metadata.title} (gen ${restarted.reconnectGeneration}).",
                                            bannerIsError = false,
                                        )
                                    }
                                    observeLiveSession(
                                        client = client,
                                        sessionId = restarted.sessionId,
                                        epoch = opEpoch,
                                        subscribeOnHost = true,
                                        forceResubscribe = true,
                                    )
                                }
                            }
                        }
                    }
                }
            } finally {
                opDrainJob = null
                _uiState.update { it.copy(isSendingInput = false) }
            }
        }
    }

    private fun replaceSessionAfterReconnect(oldSessionId: String, restarted: TerminalSessionItem) {
        val clamped = clampedSession(restarted)
        val newId = clamped.sessionId
        closedSessionIds.remove(newId)
        if (newId != oldSessionId) {
            pausedFailedBySession.remove(oldSessionId)?.let { oldPaused ->
                pausedFailedBySession[newId] = oldPaused.mapTo(mutableListOf()) { it.copy(sessionId = newId) }
            }
            val migratedOps = ArrayDeque<SessionOp>(opQueue.size)
            for (queued in opQueue) {
                migratedOps.addLast(
                    when {
                        queued.sessionId != oldSessionId -> queued
                        queued is SessionOp.SendInput -> queued.copy(sessionId = newId)
                        queued is SessionOp.ClearScrollback -> queued.copy(sessionId = newId)
                        queued is SessionOp.Reconnect -> queued.copy(sessionId = newId)
                        else -> queued
                    },
                )
            }
            opQueue.clear()
            opQueue.addAll(migratedOps)
        }
        _uiState.update { current ->
            val snap = current.snapshot ?: return@update current
            val replaced = if (snap.sessions.any { it.sessionId == oldSessionId }) {
                snap.sessions.map { if (it.sessionId == oldSessionId) clamped else it }
            } else if (snap.sessions.any { it.sessionId == newId }) {
                snap.sessions.map { if (it.sessionId == newId) clamped else it }
            } else {
                snap.sessions + clamped
            }
            val nextActive = if (snap.activeSessionId == oldSessionId || snap.activeSessionId == null) {
                newId
            } else {
                snap.activeSessionId
            }
            val nextDrafts = if (newId != oldSessionId && oldSessionId in current.draftsBySession) {
                (current.draftsBySession - oldSessionId) + (newId to current.draftsBySession[oldSessionId].orEmpty())
            } else {
                current.draftsBySession
            }
            val nextFailedCounts = if (newId != oldSessionId && oldSessionId in current.failedQueuedInputsBySession) {
                (current.failedQueuedInputsBySession - oldSessionId) + (newId to (current.failedQueuedInputsBySession[oldSessionId] ?: 0))
            } else {
                current.failedQueuedInputsBySession
            }
            val nextFailedErrors = if (newId != oldSessionId && oldSessionId in current.failedQueueErrorBySession) {
                val err = current.failedQueueErrorBySession[oldSessionId]
                val stripped = current.failedQueueErrorBySession - oldSessionId
                if (err != null) stripped + (newId to err) else stripped
            } else {
                current.failedQueueErrorBySession
            }
            current.copy(
                loadState = TerminalLoadState.Loaded(
                    TerminalSnapshot(
                        revision = snap.revision + 1L,
                        activeSessionId = nextActive,
                        resizeDebounceMs = snap.resizeDebounceMs,
                        sessions = replaced,
                    ),
                ),
                draftsBySession = nextDrafts,
                failedQueuedInputsBySession = nextFailedCounts,
                failedQueueErrorBySession = nextFailedErrors,
            )
        }
    }

    private suspend fun <T> executeSafeOp(block: suspend () -> CoreValueResult<T>): CoreValueResult<T> =
        try {
            block()
        } catch (cancel: CancellationException) {
            if (!activeScope.isActive) throw cancel
            CoreValueResult.Failure(cancel.message ?: "Terminal operation cancelled.")
        } catch (ex: Exception) {
            CoreValueResult.Failure(ex.message ?: "Terminal operation failed.")
        }

    private fun handleSendFailure(failedItem: SessionOp.SendInput, errorMessage: String) {
        if (failedItem.sessionId in closedSessionIds) return
        val remainingInputs = mutableListOf(failedItem)
        val iter = opQueue.iterator()
        while (iter.hasNext()) {
            val next = iter.next()
            if (next is SessionOp.SendInput && next.sessionId == failedItem.sessionId) {
                remainingInputs.add(next)
                iter.remove()
            }
        }

        val current = _uiState.value
        val existingDraft = current.draftsBySession[failedItem.sessionId].orEmpty()
        val isStillActive = current.activeSession?.sessionId == failedItem.sessionId
        val activeDraftEmpty = !isStillActive || current.commandInput.isEmpty()
        val canRestoreCleanlyToDraft = remainingInputs.size == 1 &&
            failedItem.restoreDraftOnFailure != null &&
            existingDraft.isEmpty() &&
            activeDraftEmpty

        if (canRestoreCleanlyToDraft) {
            val draft = failedItem.restoreDraftOnFailure!!
            _uiState.update { state ->
                val stillActive = state.activeSession?.sessionId == failedItem.sessionId
                state.copy(
                    draftsBySession = state.draftsBySession + (failedItem.sessionId to draft),
                    commandInput = if (stillActive) draft else state.commandInput,
                    bannerMessage = errorMessage,
                    bannerIsError = true,
                )
            }
        } else {
            // Preserve every unsent item in exact FIFO order even when a newer draft exists on the session.
            val bucket = pausedFailedBySession.getOrPut(failedItem.sessionId) { mutableListOf() }
            bucket.addAll(remainingInputs)
            val count = bucket.size
            _uiState.update { state ->
                state.copy(
                    failedQueuedInputsBySession = state.failedQueuedInputsBySession + (failedItem.sessionId to count),
                    failedQueueErrorBySession = state.failedQueueErrorBySession + (failedItem.sessionId to errorMessage),
                )
            }
        }
    }

    public override fun onCleared() {
        unsubscribeActiveSubscription()
        opQueue.clear()
        pausedFailedBySession.clear()
        opDrainJob?.cancel()
        opDrainJob = null
        streamObserveJob?.cancel()
        streamObserveJob = null
        observedSessionId = null
        resizeJob?.cancel()
        resizeJob = null
        super.onCleared()
    }

    private fun replaceSession(updated: TerminalSessionItem) {
        if (updated.sessionId in closedSessionIds) return
        val clamped = clampedSession(updated)
        _uiState.update { current ->
            val snap = current.snapshot ?: return@update current
            if (snap.sessions.none { it.sessionId == clamped.sessionId }) return@update current
            val replaced = snap.sessions.map { if (it.sessionId == clamped.sessionId) clamped else it }
            current.copy(
                loadState = TerminalLoadState.Loaded(
                    TerminalSnapshot(
                        revision = snap.revision + 1L,
                        activeSessionId = snap.activeSessionId ?: clamped.sessionId,
                        resizeDebounceMs = snap.resizeDebounceMs,
                        sessions = replaced,
                    ),
                ),
            )
        }
    }

    private fun clampedSnapshot(snap: TerminalSnapshot): TerminalSnapshot =
        snap.copy(sessions = snap.sessions.map(::clampedSession))

    private fun clampedSession(session: TerminalSessionItem): TerminalSessionItem {
        val cap = maxOf(1, session.metadata.scrollbackLimit)
        if (session.outputLines.size <= cap) return session
        val bounded = session.outputLines.takeLast(cap)
        return session.copy(
            metadata = session.metadata.copy(scrollbackLines = bounded.size),
            outputLines = bounded,
        )
    }

    companion object {
        fun factory(
            threadId: String?,
            coreClient: GoatCoreClient,
            environmentId: String? = null,
            terminalTarget: GoatTerminalTarget? = null,
        ): ViewModelProvider.Factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T {
                require(modelClass.isAssignableFrom(TerminalViewModel::class.java)) {
                    "Unsupported ViewModel class: ${modelClass.name}"
                }
                return TerminalViewModel(
                    threadId = threadId,
                    coreClient = coreClient,
                    environmentId = environmentId,
                    terminalTarget = terminalTarget,
                ) as T
            }
        }
    }
}
