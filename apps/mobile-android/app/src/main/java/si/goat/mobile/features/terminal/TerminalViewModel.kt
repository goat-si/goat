package si.goat.mobile.features.terminal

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
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.LiveTerminalStreamClient
import si.goat.mobile.core.TerminalSessionItem
import si.goat.mobile.core.TerminalSnapshot

class TerminalViewModel(
    private val threadId: String? = null,
    coreClient: GoatCoreClient,
    private val scope: CoroutineScope? = null,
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
    private var resizeJob: Job? = null
    private var lastRequestedResize: Triple<String, Int, Int>? = null

    /**
     * Binds the active client. On a genuine client replacement (`client !== activeClient`),
     * invalidates queued work belonging to the previous client so commands never cross client
     * boundaries.
     */
    internal fun attachClient(client: GoatCoreClient) {
        if (client === activeClient) return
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
        val gen = ++loadGeneration
        val epoch = clientEpoch
        val client = activeClient
        _uiState.update { it.copy(loadState = TerminalLoadState.Loading, bannerMessage = null, bannerIsError = false) }
        activeScope.launch {
            when (val res = client.loadTerminalSnapshot(threadId)) {
                is CoreValueResult.Failure -> {
                    if (gen != loadGeneration || epoch != clientEpoch) return@launch
                    _uiState.update { it.copy(loadState = TerminalLoadState.Failed(res.message)) }
                }
                is CoreValueResult.Success -> {
                    if (gen != loadGeneration || epoch != clientEpoch) return@launch
                    val clamped = clampedSnapshot(res.value)
                    closedSessionIds.removeAll(clamped.sessions.map { it.sessionId }.toSet())
                    val activeId = clamped.activeSessionId ?: clamped.sessions.firstOrNull()?.sessionId
                    _uiState.update { current ->
                        val restoredDraft = activeId?.let { current.draftsBySession[it] } ?: current.commandInput
                        current.copy(
                            loadState = TerminalLoadState.Loaded(clamped),
                            commandInput = restoredDraft,
                        )
                    }
                    if (activeId != null) {
                        observeLiveSession(client, activeId, epoch, subscribeOnHost = true)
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
                            clamped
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
            when (val created = client.createTerminalSession(threadId, cwd, title)) {
                is CoreValueResult.Failure -> {
                    if (gen != loadGeneration || epoch != clientEpoch) return@launch
                    _uiState.update { it.copy(bannerMessage = created.message, bannerIsError = true) }
                }
                is CoreValueResult.Success -> {
                    when (val snap = client.loadTerminalSnapshot(threadId)) {
                        is CoreValueResult.Failure -> {
                            if (gen != loadGeneration || epoch != clientEpoch) return@launch
                            _uiState.update { it.copy(bannerMessage = snap.message, bannerIsError = true) }
                        }
                        is CoreValueResult.Success -> {
                            if (gen != loadGeneration || epoch != clientEpoch) return@launch
                            val clamped = clampedSnapshot(snap.value)
                            val nextActiveId = clamped.activeSessionId ?: clamped.sessions.firstOrNull()?.sessionId
                            _uiState.update { current ->
                                current.copy(
                                    loadState = TerminalLoadState.Loaded(clamped),
                                    commandInput = nextActiveId?.let { current.draftsBySession[it] }.orEmpty(),
                                )
                            }
                            if (nextActiveId != null) {
                                observeLiveSession(client, nextActiveId, epoch, subscribeOnHost = true)
                            }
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
        val resolvedThreadId = session.threadId.ifBlank { threadId }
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
    ) {
        val streamClient = client as? LiveTerminalStreamClient ?: return
        if (observedSessionId == sessionId && streamObserveJob?.isActive == true) return
        observedSessionId = sessionId
        streamObserveJob?.cancel()
        streamObserveJob = activeScope.launch {
            if (subscribeOnHost) {
                runCatching { client.selectTerminalSession(sessionId) }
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
                TerminalControlSequence.encodeCtrl(trimmed[0]) ?: trimmed
            }
            trimmed.isEmpty() -> "\r"
            else -> trimmed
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
                    closedSessionIds.add(targetId)
                    opQueue.removeAll { it.sessionId == targetId }
                    pausedFailedBySession.remove(targetId)
                    val clamped = clampedSnapshot(res.value)
                    _uiState.update { current ->
                        val nextActiveId = clamped.activeSessionId ?: clamped.sessions.firstOrNull()?.sessionId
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
                }
            }
        }
    }

    private fun enqueueSendInput(
        sessionId: String,
        payload: String,
        restoreDraftOnFailure: String? = null,
    ) {
        val item = SessionOp.SendInput(
            sessionId = sessionId,
            clientEpoch = clientEpoch,
            payload = payload,
            restoreDraftOnFailure = restoreDraftOnFailure,
        )
        val existingPaused = pausedFailedBySession[sessionId]
        if (existingPaused != null && existingPaused.isNotEmpty()) {
            existingPaused.add(item)
            _uiState.update { current ->
                current.copy(
                    failedQueuedInputsBySession = current.failedQueuedInputsBySession + (sessionId to existingPaused.size),
                )
            }
            return
        }
        opQueue.addLast(item)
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
                                    replaceSession(result.value)
                                    _uiState.update {
                                        it.copy(
                                            isReconnecting = false,
                                            bannerMessage = "Reconnected ${result.value.metadata.title} (gen ${result.value.reconnectGeneration}).",
                                            bannerIsError = false,
                                        )
                                    }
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

    override fun onCleared() {
        opQueue.clear()
        pausedFailedBySession.clear()
        opDrainJob?.cancel()
        opDrainJob = null
        streamObserveJob?.cancel()
        streamObserveJob = null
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
        ): ViewModelProvider.Factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T {
                require(modelClass.isAssignableFrom(TerminalViewModel::class.java)) {
                    "Unsupported ViewModel class: ${modelClass.name}"
                }
                return TerminalViewModel(threadId = threadId, coreClient = coreClient) as T
            }
        }
    }
}
