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
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.devtools.LiveTerminalStreamClient
import si.goat.mobile.features.devtools.TerminalDimensions
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalSnapshot
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.navigation.GoatTerminalTarget

class TerminalViewModel(
    private val threadId: String? = null,
    coreClient: GoatCoreClient,
    private val scope: CoroutineScope? = null,
    private val environmentId: String? = null,
    private val terminalTarget: GoatTerminalTarget? = null,
    private val terminalStore: RustTerminalStoreAdapter = RustTerminalStoreAdapter.create(),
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
    private val activeScope: CoroutineScope get() = scope ?: viewModelScope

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
            return fleet.transportEnvironmentId to JSONObject().put("nodeId", target).put("name", catalogEnv.label.ifBlank { target })
        }
        val remoteMachinesMap = (activeClient as? GoatRemoteMachinesSource)?.remoteMachines?.value.orEmpty()
        val peerDisplayName = remoteMachinesMap[target]
        if (!peerDisplayName.isNullOrBlank()) {
            val transportHub = (activeClient as? FleetHubClient)?.fleetHubId?.value
                ?.takeIf { it.isNotBlank() && it != target && it !in remoteMachinesMap }
                ?: activeClient.workspace.value.hosts.firstOrNull { it.isActive && it.id != target && !remoteMachinesMap.containsKey(it.id) }?.id
                ?: activeClient.workspace.value.hosts.firstOrNull { it.isOnline && it.id != target && !remoteMachinesMap.containsKey(it.id) }?.id
            return transportHub to JSONObject().put("nodeId", target).put("name", peerDisplayName)
        }
        return target to null
    }

    private fun unsubscribeActiveSubscription(client: GoatCoreClient = activeClient) {
        val sub = activeSubscription ?: return
        activeSubscription = null
        (client as? LiveViewHostRpc)?.unsubscribeLiveViewTopic(sub.environmentId, sub.subId)
    }

    private fun syncStoreFromSnapshot(snap: TerminalSnapshot, activeIdOverride: String? = snap.activeSessionId): TerminalSnapshot {
        terminalStore.clear()
        val clampedSessions = snap.sessions.map { terminalStore.upsertItem(it) }
        val resolvedActive = activeIdOverride?.takeIf { id -> clampedSessions.any { it.sessionId == id } }
            ?: clampedSessions.firstOrNull()?.sessionId
        terminalStore.setActiveSession(resolvedActive)
        return snap.copy(activeSessionId = resolvedActive, sessions = clampedSessions)
    }

    internal fun attachClient(client: GoatCoreClient) {
        if (client === activeClient) return
        unsubscribeActiveSubscription(activeClient)
        activeClient = client
        clientEpoch += 1L
        terminalStore.clear()
        opQueue.clear()
        pausedFailedBySession.clear()
        closedSessionIds.clear()
        opDrainJob?.cancel(); opDrainJob = null
        streamObserveJob?.cancel(); streamObserveJob = null
        observedSessionId = null
        resizeJob?.cancel(); resizeJob = null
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
        val effectiveThreadKey = resolvedThreadKey() ?: run {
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
                    val target = if (!didApplyInitialTarget) terminalTarget else null
                    didApplyInitialTarget = true
                    if (target is GoatTerminalTarget.ProjectScript && res.value.sessions.isEmpty()) {
                        val emptySynced = syncStoreFromSnapshot(res.value)
                        _uiState.update { it.copy(loadState = TerminalLoadState.Loaded(emptySynced)) }
                        createSession(title = target.scriptId)
                        return@launch
                    }
                    val requestedExistingId = (target as? GoatTerminalTarget.Existing)?.terminalId?.takeIf { it.isNotBlank() }
                    val desiredActive = when {
                        requestedExistingId != null && res.value.sessions.any { it.sessionId == requestedExistingId } -> requestedExistingId
                        else -> res.value.activeSessionId
                    }
                    val resolvedSnapshot = syncStoreFromSnapshot(res.value, desiredActive)
                    closedSessionIds.removeAll(resolvedSnapshot.sessions.map { it.sessionId }.toSet())
                    val activeId = resolvedSnapshot.activeSessionId
                    _uiState.update { current ->
                        current.copy(
                            loadState = TerminalLoadState.Loaded(resolvedSnapshot),
                            commandInput = activeId?.let { current.draftsBySession[it] } ?: current.commandInput,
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
        saveCurrentDraftAndClearBanner()
        val currentSnapshot = _uiState.value.snapshot
        if (client is LiveViewHostRpc && currentSnapshot != null && currentSnapshot.sessions.any { it.sessionId == sessionId }) {
            terminalStore.setActiveSession(sessionId)
            _uiState.update { current ->
                val snap = current.snapshot ?: return@update current
                current.copy(
                    loadState = TerminalLoadState.Loaded(snap.copy(revision = snap.revision + 1L, activeSessionId = sessionId)),
                    commandInput = current.draftsBySession[sessionId].orEmpty(),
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
                    var resolvedActiveId: String? = null
                    _uiState.update { current ->
                        val existing = current.snapshot?.sessions.orEmpty()
                        val rawMerged = if (res.value.sessions.isEmpty() && existing.isNotEmpty()) {
                            res.value.copy(activeSessionId = res.value.activeSessionId ?: sessionId, sessions = existing)
                        } else {
                            res.value.copy(activeSessionId = sessionId.takeIf { id -> res.value.sessions.any { it.sessionId == id } } ?: res.value.activeSessionId)
                        }
                        val synced = syncStoreFromSnapshot(rawMerged)
                        resolvedActiveId = synced.activeSessionId
                        current.copy(
                            loadState = TerminalLoadState.Loaded(synced),
                            commandInput = resolvedActiveId?.let { current.draftsBySession[it] }.orEmpty(),
                        )
                    }
                    resolvedActiveId?.let { observeLiveSession(client, it, epoch, subscribeOnHost = false) }
                }
            }
        }
    }

    fun createSession(cwd: String? = null, title: String? = null) {
        val effectiveThreadKey = resolvedThreadKey() ?: run {
            _uiState.update { it.copy(bannerMessage = "Open a thread to start a terminal session.", bannerIsError = true) }
            return
        }
        val gen = ++loadGeneration
        val epoch = clientEpoch
        val client = activeClient
        saveCurrentDraftAndClearBanner()
        activeScope.launch {
            when (val created = client.createTerminalSession(effectiveThreadKey, cwd, title)) {
                is CoreValueResult.Failure -> {
                    if (gen != loadGeneration || epoch != clientEpoch) return@launch
                    _uiState.update { it.copy(bannerMessage = created.message, bannerIsError = true) }
                }
                is CoreValueResult.Success -> {
                    val createdSession = terminalStore.upsertItem(created.value)
                    closedSessionIds.remove(createdSession.sessionId)
                    val nextSnap = when (val snap = client.loadTerminalSnapshot(effectiveThreadKey)) {
                        is CoreValueResult.Failure -> {
                            val existing = _uiState.value.snapshot?.sessions.orEmpty()
                            val merged = if (existing.any { it.sessionId == createdSession.sessionId }) existing else existing + createdSession
                            TerminalSnapshot((_uiState.value.snapshot?.revision ?: 0L) + 1L, createdSession.sessionId, sessions = merged)
                        }
                        is CoreValueResult.Success -> {
                            val list = if (snap.value.sessions.any { it.sessionId == createdSession.sessionId }) snap.value.sessions else snap.value.sessions + createdSession
                            snap.value.copy(activeSessionId = createdSession.sessionId, sessions = list)
                        }
                    }
                    if (gen != loadGeneration || epoch != clientEpoch) return@launch
                    val synced = syncStoreFromSnapshot(nextSnap, createdSession.sessionId)
                    _uiState.update { current ->
                        current.copy(
                            loadState = TerminalLoadState.Loaded(synced),
                            commandInput = current.draftsBySession[createdSession.sessionId].orEmpty(),
                        )
                    }
                    observeLiveSession(client, createdSession.sessionId, epoch, subscribeOnHost = true, forceResubscribe = true)
                }
            }
        }
    }

    private fun saveCurrentDraftAndClearBanner() {
        _uiState.update { current ->
            val prevId = current.activeSession?.sessionId
            current.copy(
                draftsBySession = if (prevId != null) current.draftsBySession + (prevId to current.commandInput) else current.draftsBySession,
                bannerMessage = null,
                bannerIsError = false,
                ctrlModifierActive = false,
            )
        }
    }

    fun toggleCtrlModifier() = _uiState.update { it.copy(ctrlModifierActive = !it.ctrlModifierActive) }
    fun toggleSoftWrap() = _uiState.update { it.copy(softWrapEnabled = !it.softWrapEnabled) }
    fun toggleBrowseMode() = _uiState.update {
        val nextBrowse = !it.browseMode
        it.copy(browseMode = nextBrowse, ctrlModifierActive = if (nextBrowse) false else it.ctrlModifierActive)
    }
    fun exitBrowseMode() = _uiState.update { it.copy(browseMode = false) }
    fun consumeScrollToBottom() = _uiState.update { it.copy(pendingScrollToBottomSessionId = null) }
    fun dismissBanner() = _uiState.update { it.copy(bannerMessage = null, bannerIsError = false) }

    fun resizeActiveSession(cols: Int, rows: Int) {
        val state = _uiState.value
        val session = state.activeSession ?: return
        val client = activeClient as? LiveTerminalStreamClient ?: return
        val dims = TerminalDimensions(cols.coerceIn(20, 500), rows.coerceIn(5, 200))
        val nowMs = System.currentTimeMillis()
        terminalStore.upsertItem(session)
        val outcome = terminalStore.requestResize(session.sessionId, dims, nowMs)
        if (outcome !is RustTerminalResizeOutcome.Debounced) return
        val debounceMs = state.snapshot?.resizeDebounceMs?.coerceAtLeast(0L) ?: 0L
        val epoch = clientEpoch
        val sessionId = session.sessionId
        val resolvedThreadId = session.threadId.ifBlank { resolvedThreadKey() }
        resizeJob?.cancel()
        resizeJob = activeScope.launch {
            if (debounceMs > 0L) delay(debounceMs)
            if (epoch != clientEpoch || sessionId in closedSessionIds) return@launch
            val commits = terminalStore.flushDueResizes(outcome.flushAtMs)
            val commitDims = commits.firstOrNull { it.sessionId == sessionId }?.dimensions ?: dims
            val res = executeSafeOp {
                client.resizeTerminalSession(sessionId, commitDims.cols, commitDims.rows, resolvedThreadId)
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
        if (observedSessionId != sessionId || forceResubscribe) unsubscribeActiveSubscription(client)
        observedSessionId = sessionId
        streamObserveJob?.cancel()
        streamObserveJob = activeScope.launch {
            if (subscribeOnHost) {
                val liveRpc = client as? LiveViewHostRpc
                val session = _uiState.value.sessions.firstOrNull { it.sessionId == sessionId }
                val rawTid = session?.threadId?.takeIf { it.isNotBlank() }
                    ?: threadId?.let { HostScopedThreadId.parse(it).threadId }?.takeIf { it.isNotBlank() }
                if (liveRpc != null) {
                    val (transportEnv, machineRef) = resolveTransportAndMachine(resolvedEnvironmentId(session))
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
                            "terminal:$sessionId",
                            transportEnv,
                            LiveGoatCoreClientDevSurfaces.TOPIC_SUBSCRIBE_TERMINAL,
                            params,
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
            streamClient.observeTerminalSession(sessionId).filterNotNull().collect { liveItem ->
                if (epoch != clientEpoch || liveItem.sessionId in closedSessionIds) return@collect
                replaceSession(liveItem)
            }
        }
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
            state.ctrlModifierActive && trimmed.length == 1 -> TerminalControlSequence.encodeCtrl(trimmed[0]) ?: "$trimmed\r"
            trimmed.isEmpty() -> "\r"
            else -> trimmed.replace("\r\n", "\r").replace('\n', '\r').let { if (it.endsWith('\r')) it else "$it\r" }
        }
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
        enqueueSendInput(session.sessionId, payload, restoreDraftOnFailure = if (trimmed.isEmpty()) null else raw)
    }

    fun sendQuickKey(key: TerminalQuickKey) {
        val session = _uiState.value.activeSession ?: return
        if (!session.status.isInteractive) return
        _uiState.update {
            it.copy(ctrlModifierActive = false, bannerMessage = null, bannerIsError = false, pendingScrollToBottomSessionId = session.sessionId)
        }
        enqueueSendInput(session.sessionId, key.sequence)
    }

    fun retryFailedInputs() {
        val session = _uiState.value.activeSession ?: return
        val paused = pausedFailedBySession.remove(session.sessionId)?.takeIf { it.isNotEmpty() } ?: return
        paused.forEach { opQueue.addLast(it.copy(clientEpoch = clientEpoch)) }
        _uiState.update {
            it.copy(
                failedQueuedInputsBySession = it.failedQueuedInputsBySession - session.sessionId,
                failedQueueErrorBySession = it.failedQueueErrorBySession - session.sessionId,
                pendingScrollToBottomSessionId = session.sessionId,
            )
        }
        ensureDrainRunning()
    }

    fun discardFailedInputs() {
        val session = _uiState.value.activeSession ?: return
        pausedFailedBySession.remove(session.sessionId)
        _uiState.update {
            it.copy(
                failedQueuedInputsBySession = it.failedQueuedInputsBySession - session.sessionId,
                failedQueueErrorBySession = it.failedQueueErrorBySession - session.sessionId,
            )
        }
    }

    fun copyActiveSessionOutput(): String? {
        val session = _uiState.value.activeSession ?: return null
        val plain = session.outputLines.joinToString("\n") { TerminalAnsiParser.stripAnsi(it.text) }
        _uiState.update {
            it.copy(bannerMessage = "Copied ${session.outputLines.size} line(s) from ${session.metadata.title}.", bannerIsError = false)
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
        runCatching { terminalStore.beginReconnect(session.sessionId, session.reconnectGeneration + 1L) }
        _uiState.update { it.copy(isReconnecting = true, bannerMessage = null, bannerIsError = false) }
        opQueue.addLast(SessionOp.Reconnect(session.sessionId, clientEpoch))
        ensureDrainRunning()
    }

    fun requestKillActiveSession() = _uiState.update { it.copy(pendingKillSessionId = it.activeSession?.sessionId) }
    fun cancelKillSession() = _uiState.update { it.copy(pendingKillSessionId = null) }

    fun confirmKillSession() {
        val targetId = _uiState.value.pendingKillSessionId ?: return
        val gen = ++loadGeneration
        val epoch = clientEpoch
        val client = activeClient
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
                        streamObserveJob?.cancel(); streamObserveJob = null; observedSessionId = null
                    }
                    terminalStore.closeSession(targetId)
                    terminalStore.removeSession(targetId)
                    closedSessionIds.add(targetId)
                    opQueue.removeAll { it.sessionId == targetId }
                    pausedFailedBySession.remove(targetId)
                    val synced = syncStoreFromSnapshot(res.value)
                    val nextActiveId = synced.activeSessionId
                    _uiState.update { current ->
                        current.copy(
                            loadState = TerminalLoadState.Loaded(synced),
                            commandInput = nextActiveId?.let { current.draftsBySession[it] }.orEmpty(),
                            draftsBySession = current.draftsBySession - targetId,
                            failedQueuedInputsBySession = current.failedQueuedInputsBySession - targetId,
                            failedQueueErrorBySession = current.failedQueueErrorBySession - targetId,
                            bannerMessage = "Closed terminal session.",
                            bannerIsError = false,
                        )
                    }
                    nextActiveId?.let { observeLiveSession(client, it, epoch, subscribeOnHost = true) }
                }
            }
        }
    }

    private fun enqueueSendInput(sessionId: String, payload: String, restoreDraftOnFailure: String? = null) {
        val chunks = LiveGoatCoreClientDevSurfaces.chunkTerminalInputUtf16(payload).filter { it.isNotEmpty() }
        if (chunks.isEmpty()) return
        val items = chunks.mapIndexed { idx, chunk ->
            SessionOp.SendInput(sessionId, clientEpoch, chunk, if (idx == 0) restoreDraftOnFailure else null)
        }
        val existingPaused = pausedFailedBySession[sessionId]
        if (existingPaused != null && existingPaused.isNotEmpty()) {
            existingPaused.addAll(items)
            _uiState.update { it.copy(failedQueuedInputsBySession = it.failedQueuedInputsBySession + (sessionId to existingPaused.size)) }
            return
        }
        items.forEach(opQueue::addLast)
        ensureDrainRunning()
    }

    private fun ensureDrainRunning() {
        if (opDrainJob?.isActive == true) return
        if (opQueue.isEmpty()) {
            _uiState.update { it.copy(isSendingInput = false) }
            return
        }
        if (opQueue.any { it is SessionOp.SendInput }) _uiState.update { it.copy(isSendingInput = true) }
        opDrainJob = activeScope.launch {
            try {
                while (opQueue.isNotEmpty()) {
                    val op = opQueue.removeFirst()
                    if (op.clientEpoch != clientEpoch || op.sessionId in closedSessionIds) {
                        if (op is SessionOp.Reconnect) _uiState.update { it.copy(isReconnecting = false) }
                        continue
                    }
                    val client = activeClient
                    when (op) {
                        is SessionOp.SendInput -> {
                            _uiState.update { it.copy(isSendingInput = true) }
                            val result = executeSafeOp { client.sendTerminalInput(op.sessionId, op.payload) }
                            if (op.clientEpoch != clientEpoch || op.sessionId in closedSessionIds) continue
                            when (result) {
                                is CoreValueResult.Failure -> handleSendFailure(op, result.message)
                                is CoreValueResult.Success -> replaceSession(result.value)
                            }
                        }
                        is SessionOp.ClearScrollback -> {
                            val result = executeSafeOp { client.clearTerminalScrollback(op.sessionId) }
                            if (op.clientEpoch != clientEpoch || op.sessionId in closedSessionIds) continue
                            when (result) {
                                is CoreValueResult.Failure -> _uiState.update { it.copy(bannerMessage = result.message, bannerIsError = true) }
                                is CoreValueResult.Success -> {
                                    replaceSession(result.value)
                                    _uiState.update { it.copy(bannerMessage = "Cleared scrollback for ${result.value.metadata.title}.", bannerIsError = false) }
                                }
                            }
                        }
                        is SessionOp.Reconnect -> {
                            val result = executeSafeOp { client.reconnectTerminalSession(op.sessionId) }
                            if (op.clientEpoch != clientEpoch || op.sessionId in closedSessionIds) {
                                _uiState.update { it.copy(isReconnecting = false) }
                                continue
                            }
                            when (result) {
                                is CoreValueResult.Failure -> _uiState.update {
                                    it.copy(isReconnecting = false, bannerMessage = result.message, bannerIsError = true)
                                }
                                is CoreValueResult.Success -> {
                                    replaceSessionAfterReconnect(op.sessionId, result.value)
                                    _uiState.update {
                                        it.copy(
                                            isReconnecting = false,
                                            bannerMessage = "Reconnected ${result.value.metadata.title} (gen ${result.value.reconnectGeneration}).",
                                            bannerIsError = false,
                                        )
                                    }
                                    observeLiveSession(client, result.value.sessionId, op.clientEpoch, subscribeOnHost = true, forceResubscribe = true)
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
        val clamped = terminalStore.upsertItem(restarted)
        runCatching { terminalStore.completeReconnect(clamped.sessionId, clamped.reconnectGeneration, clamped.reconnectGeneration, 0L) }
        val newId = clamped.sessionId
        closedSessionIds.remove(newId)
        if (newId != oldSessionId) {
            terminalStore.removeSession(oldSessionId)
            pausedFailedBySession.remove(oldSessionId)?.let { oldPaused ->
                pausedFailedBySession[newId] = oldPaused.mapTo(mutableListOf()) { it.copy(sessionId = newId) }
            }
            val migrated = opQueue.map { q ->
                when {
                    q.sessionId != oldSessionId -> q
                    q is SessionOp.SendInput -> q.copy(sessionId = newId)
                    q is SessionOp.ClearScrollback -> q.copy(sessionId = newId)
                    q is SessionOp.Reconnect -> q.copy(sessionId = newId)
                    else -> q
                }
            }
            opQueue.clear()
            opQueue.addAll(migrated)
        }
        _uiState.update { current ->
            val snap = current.snapshot ?: return@update current
            val replaced = when {
                snap.sessions.any { it.sessionId == oldSessionId } -> snap.sessions.map { if (it.sessionId == oldSessionId) clamped else it }
                snap.sessions.any { it.sessionId == newId } -> snap.sessions.map { if (it.sessionId == newId) clamped else it }
                else -> snap.sessions + clamped
            }
            val nextActive = if (snap.activeSessionId == oldSessionId || snap.activeSessionId == null) newId else snap.activeSessionId
            terminalStore.setActiveSession(nextActive)
            val rekey = { map: Map<String, String> ->
                if (newId != oldSessionId && oldSessionId in map) (map - oldSessionId) + (newId to map.getValue(oldSessionId)) else map
            }
            val rekeyInt = { map: Map<String, Int> ->
                if (newId != oldSessionId && oldSessionId in map) (map - oldSessionId) + (newId to map.getValue(oldSessionId)) else map
            }
            current.copy(
                loadState = TerminalLoadState.Loaded(snap.copy(revision = snap.revision + 1L, activeSessionId = nextActive, sessions = replaced)),
                draftsBySession = rekey(current.draftsBySession),
                failedQueuedInputsBySession = rekeyInt(current.failedQueuedInputsBySession),
                failedQueueErrorBySession = rekey(current.failedQueueErrorBySession),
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
        val remaining = mutableListOf(failedItem)
        val iter = opQueue.iterator()
        while (iter.hasNext()) {
            val next = iter.next()
            if (next is SessionOp.SendInput && next.sessionId == failedItem.sessionId) {
                remaining.add(next)
                iter.remove()
            }
        }
        val current = _uiState.value
        val activeDraftEmpty = current.activeSession?.sessionId != failedItem.sessionId || current.commandInput.isEmpty()
        if (remaining.size == 1 && failedItem.restoreDraftOnFailure != null &&
            current.draftsBySession[failedItem.sessionId].isNullOrEmpty() && activeDraftEmpty
        ) {
            val draft = failedItem.restoreDraftOnFailure
            _uiState.update { state ->
                state.copy(
                    draftsBySession = state.draftsBySession + (failedItem.sessionId to draft),
                    commandInput = if (state.activeSession?.sessionId == failedItem.sessionId) draft else state.commandInput,
                    bannerMessage = errorMessage,
                    bannerIsError = true,
                )
            }
        } else {
            val bucket = pausedFailedBySession.getOrPut(failedItem.sessionId) { mutableListOf() }.apply { addAll(remaining) }
            _uiState.update {
                it.copy(
                    failedQueuedInputsBySession = it.failedQueuedInputsBySession + (failedItem.sessionId to bucket.size),
                    failedQueueErrorBySession = it.failedQueueErrorBySession + (failedItem.sessionId to errorMessage),
                )
            }
        }
    }

    public override fun onCleared() {
        unsubscribeActiveSubscription()
        terminalStore.clear()
        opQueue.clear()
        pausedFailedBySession.clear()
        opDrainJob?.cancel(); opDrainJob = null
        streamObserveJob?.cancel(); streamObserveJob = null; observedSessionId = null
        resizeJob?.cancel(); resizeJob = null
        super.onCleared()
    }

    private fun replaceSession(updated: TerminalSessionItem) {
        if (updated.sessionId in closedSessionIds) return
        val clamped = terminalStore.upsertItem(updated)
        _uiState.update { current ->
            val snap = current.snapshot ?: return@update current
            if (snap.sessions.none { it.sessionId == clamped.sessionId }) return@update current
            current.copy(
                loadState = TerminalLoadState.Loaded(
                    snap.copy(
                        revision = snap.revision + 1L,
                        activeSessionId = snap.activeSessionId ?: clamped.sessionId,
                        sessions = snap.sessions.map { if (it.sessionId == clamped.sessionId) clamped else it },
                    ),
                ),
            )
        }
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
                return TerminalViewModel(threadId, coreClient, null, environmentId, terminalTarget) as T
            }
        }
    }
}
