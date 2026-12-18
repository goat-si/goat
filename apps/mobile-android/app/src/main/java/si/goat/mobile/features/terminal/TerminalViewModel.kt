package si.goat.mobile.features.terminal

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.TerminalSessionItem
import si.goat.mobile.core.TerminalSnapshot

class TerminalViewModel(
    private val threadId: String? = null,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
) {
    private val _uiState = MutableStateFlow(TerminalUiState())
    val uiState: StateFlow<TerminalUiState> = _uiState.asStateFlow()

    private var loadGeneration = 0L

    fun load() {
        val gen = ++loadGeneration
        _uiState.update { it.copy(loadState = TerminalLoadState.Loading, bannerMessage = null) }
        scope.launch {
            when (val res = coreClient.loadTerminalSnapshot(threadId)) {
                is CoreValueResult.Failure -> {
                    if (gen != loadGeneration) return@launch
                    _uiState.update { it.copy(loadState = TerminalLoadState.Failed(res.message)) }
                }
                is CoreValueResult.Success -> {
                    if (gen != loadGeneration) return@launch
                    _uiState.update { it.copy(loadState = TerminalLoadState.Loaded(clampedSnapshot(res.value))) }
                }
            }
        }
    }

    fun selectSession(sessionId: String) {
        _uiState.update { it.copy(bannerMessage = null) }
        scope.launch {
            when (val res = coreClient.selectTerminalSession(sessionId)) {
                is CoreValueResult.Failure -> _uiState.update { it.copy(bannerMessage = res.message) }
                is CoreValueResult.Success -> _uiState.update { it.copy(loadState = TerminalLoadState.Loaded(clampedSnapshot(res.value))) }
            }
        }
    }

    fun createSession(cwd: String? = null, title: String? = null) {
        _uiState.update { it.copy(bannerMessage = null) }
        scope.launch {
            when (val created = coreClient.createTerminalSession(threadId, cwd, title)) {
                is CoreValueResult.Failure -> _uiState.update { it.copy(bannerMessage = created.message) }
                is CoreValueResult.Success -> {
                    when (val snap = coreClient.loadTerminalSnapshot(threadId)) {
                        is CoreValueResult.Failure -> _uiState.update { it.copy(bannerMessage = snap.message) }
                        is CoreValueResult.Success -> _uiState.update { it.copy(loadState = TerminalLoadState.Loaded(clampedSnapshot(snap.value))) }
                    }
                }
            }
        }
    }

    fun updateCommandInput(text: String) {
        _uiState.update { it.copy(commandInput = text) }
    }

    fun submitCommand() {
        val state = _uiState.value
        val trimmed = state.commandInput.trim()
        val session = state.activeSession ?: return
        if (trimmed.isEmpty() || state.isSendingInput) return
        val draft = state.commandInput
        _uiState.update { it.copy(commandInput = "", isSendingInput = true, bannerMessage = null) }
        scope.launch {
            when (val res = coreClient.sendTerminalInput(session.sessionId, trimmed)) {
                is CoreValueResult.Failure -> {
                    _uiState.update { current ->
                        current.copy(
                            commandInput = current.commandInput.ifEmpty { draft },
                            isSendingInput = false,
                            bannerMessage = res.message,
                        )
                    }
                }
                is CoreValueResult.Success -> {
                    replaceSession(res.value)
                    _uiState.update { it.copy(isSendingInput = false) }
                }
            }
        }
    }

    fun sendQuickKey(key: TerminalQuickKey) {
        val state = _uiState.value
        val session = state.activeSession ?: return
        if (state.isSendingInput) return
        _uiState.update { it.copy(isSendingInput = true, bannerMessage = null) }
        scope.launch {
            when (val res = coreClient.sendTerminalInput(session.sessionId, key.sequence)) {
                is CoreValueResult.Failure -> _uiState.update {
                    it.copy(isSendingInput = false, bannerMessage = res.message)
                }
                is CoreValueResult.Success -> {
                    replaceSession(res.value)
                    _uiState.update { it.copy(isSendingInput = false) }
                }
            }
        }
    }

    fun clearScrollback() {
        val session = _uiState.value.activeSession ?: return
        _uiState.update { it.copy(bannerMessage = null) }
        scope.launch {
            when (val res = coreClient.clearTerminalScrollback(session.sessionId)) {
                is CoreValueResult.Failure -> _uiState.update { it.copy(bannerMessage = res.message) }
                is CoreValueResult.Success -> {
                    replaceSession(res.value)
                    _uiState.update { it.copy(bannerMessage = "Cleared scrollback for ${res.value.metadata.title}.") }
                }
            }
        }
    }

    fun reconnectActiveSession() {
        val state = _uiState.value
        val session = state.activeSession ?: return
        if (state.isReconnecting) return
        _uiState.update { it.copy(isReconnecting = true, bannerMessage = null) }
        scope.launch {
            when (val res = coreClient.reconnectTerminalSession(session.sessionId)) {
                is CoreValueResult.Failure -> _uiState.update {
                    it.copy(isReconnecting = false, bannerMessage = res.message)
                }
                is CoreValueResult.Success -> {
                    replaceSession(res.value)
                    _uiState.update {
                        it.copy(
                            isReconnecting = false,
                            bannerMessage = "Reconnected ${res.value.metadata.title} (gen ${res.value.reconnectGeneration}).",
                        )
                    }
                }
            }
        }
    }

    fun requestKillActiveSession() {
        _uiState.update { it.copy(pendingKillSessionId = it.activeSession?.sessionId) }
    }

    fun cancelKillSession() {
        _uiState.update { it.copy(pendingKillSessionId = null) }
    }

    fun confirmKillSession() {
        val targetId = _uiState.value.pendingKillSessionId ?: return
        _uiState.update { it.copy(pendingKillSessionId = null, bannerMessage = null) }
        scope.launch {
            when (val res = coreClient.closeTerminalSession(targetId)) {
                is CoreValueResult.Failure -> _uiState.update { it.copy(bannerMessage = res.message) }
                is CoreValueResult.Success -> _uiState.update {
                    it.copy(
                        loadState = TerminalLoadState.Loaded(clampedSnapshot(res.value)),
                        bannerMessage = "Closed terminal session.",
                    )
                }
            }
        }
    }

    private fun replaceSession(updated: TerminalSessionItem) {
        val clamped = clampedSession(updated)
        _uiState.update { current ->
            val snap = current.snapshot ?: return@update current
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
}
