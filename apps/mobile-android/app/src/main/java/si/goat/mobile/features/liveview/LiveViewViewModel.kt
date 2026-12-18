package si.goat.mobile.features.liveview

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/**
 * StateFlow ViewModel for the GOAT 2 Native Android Live View surface.
 * Enforces fail-closed privacy curtain visibility, lease gating, and zero-retention keystroke redaction.
 */
class LiveViewViewModel(
    val client: LiveViewClient,
    private val nowProvider: () -> Long = { System.currentTimeMillis() },
) {
    private val _uiState = MutableStateFlow(LiveViewUiState())
    val uiState: StateFlow<LiveViewUiState> = _uiState.asStateFlow()

    val selectedSession: LiveViewSession?
        get() = _uiState.value.selectedSession

    val isCurtainOverlayVisible: Boolean
        get() = _uiState.value.isCurtainOverlayVisible

    val activeCurtainReason: PrivacyCurtainReason
        get() = _uiState.value.activeCurtainReason

    val hasActiveLocalControlLease: Boolean
        get() = _uiState.value.hasActiveLocalControlLease(nowProvider())

    val leaseRemainingSeconds: Int
        get() = _uiState.value.leaseRemainingSeconds(nowProvider())

    fun updatePendingSecureText(text: String) {
        _uiState.update { it.copy(pendingSecureText = text) }
    }

    suspend fun load() {
        _uiState.update { it.copy(loadState = LiveViewLoadState.Loading, lastError = null) }
        try {
            val loaded = client.listSessions()
            _uiState.update { state ->
                val nextSelectedId = state.selectedSessionId?.takeIf { id ->
                    loaded.any { it.sessionId == id }
                } ?: loaded.firstOrNull()?.sessionId
                val updated = state.copy(
                    sessions = loaded,
                    selectedSessionId = nextSelectedId,
                    loadState = LiveViewLoadState.Loaded,
                )
                if (updated.isCurtainOverlayVisible && updated.pendingSecureText.isNotEmpty()) {
                    updated.copy(pendingSecureText = "")
                } else {
                    updated
                }
            }
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: LiveViewDomainError) {
            handleDomainError(error, updateLoadState = true)
        } catch (error: Exception) {
            _uiState.update {
                it.copy(
                    loadState = LiveViewLoadState.Failed(
                        error.message ?: "Live View unavailable",
                    ),
                )
            }
        }
    }

    fun selectSession(sessionId: String) {
        _uiState.update { state ->
            if (state.sessions.none { it.sessionId == sessionId }) return@update state
            val next = state.copy(
                selectedSessionId = sessionId,
                lastValidatedInput = null,
                lastError = null,
            )
            if (next.isCurtainOverlayVisible && next.pendingSecureText.isNotEmpty()) {
                next.copy(pendingSecureText = "")
            } else {
                next
            }
        }
    }

    suspend fun takeControl(ttlMs: Long = 60_000L) {
        val sessionId = selectedSession?.sessionId ?: return
        _uiState.update { it.copy(lastError = null) }
        try {
            val updated = client.acquireControl(
                sessionId = sessionId,
                nowMs = nowProvider(),
                ttlMs = ttlMs,
            )
            replaceLocalSession(updated)
            _uiState.update {
                it.copy(
                    feedback = LiveViewActionFeedback(
                        message = "Control lease granted.",
                        tone = LiveViewActionFeedback.Tone.SUCCESS,
                    ),
                )
            }
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: LiveViewDomainError) {
            handleDomainError(error, updateLoadState = error is LiveViewDomainError.Offline)
        } catch (error: Exception) {
            _uiState.update {
                it.copy(
                    feedback = LiveViewActionFeedback(
                        message = error.message ?: "Failed to acquire control",
                        tone = LiveViewActionFeedback.Tone.DANGER,
                    ),
                )
            }
        }
    }

    suspend fun releaseControl() {
        val sessionId = selectedSession?.sessionId ?: return
        _uiState.update { it.copy(lastError = null) }
        try {
            val updated = client.releaseControl(sessionId)
            replaceLocalSession(updated)
            _uiState.update {
                it.copy(
                    feedback = LiveViewActionFeedback(
                        message = "Control lease released.",
                        tone = LiveViewActionFeedback.Tone.NEUTRAL,
                    ),
                )
            }
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: LiveViewDomainError) {
            handleDomainError(error, updateLoadState = error is LiveViewDomainError.Offline)
        } catch (error: Exception) {
            _uiState.update {
                it.copy(
                    feedback = LiveViewActionFeedback(
                        message = error.message ?: "Failed to release control",
                        tone = LiveViewActionFeedback.Tone.DANGER,
                    ),
                )
            }
        }
    }

    /** Immediately wipes ephemeral input, revokes control, disables live access, and engages ACCESS_OFF curtain. */
    suspend fun emergencyStop() {
        wipePendingSecureText()
        _uiState.update { it.copy(lastValidatedInput = null) }
        val session = selectedSession ?: return
        val sessionId = session.sessionId
        _uiState.update { it.copy(lastError = null) }

        // Fail closed locally first so UI blocks immediately even if transport fails.
        val failClosedLocal = session.copy(
            controlLease = ControlLease.NONE,
            accessMode = LiveViewAccessMode.OFF,
            privacyCurtain = PrivacyCurtainState.Engaged(PrivacyCurtainReason.ACCESS_OFF),
            telemetry = session.telemetry.copy(frameRedacted = true),
        )
        replaceLocalSession(failClosedLocal)

        try {
            val updated = client.emergencyStop(sessionId)
            replaceLocalSession(updated)
            _uiState.update {
                it.copy(
                    feedback = LiveViewActionFeedback(
                        message = "Emergency Stop engaged. Control revoked and live access turned off.",
                        tone = LiveViewActionFeedback.Tone.DANGER,
                    ),
                )
            }
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: LiveViewDomainError) {
            handleDomainError(error, updateLoadState = false)
        } catch (error: Exception) {
            _uiState.update {
                it.copy(
                    feedback = LiveViewActionFeedback(
                        message = error.message ?: "Emergency Stop transport error",
                        tone = LiveViewActionFeedback.Tone.DANGER,
                    ),
                )
            }
        }
    }

    suspend fun dispatchTap(x: Double, y: Double): ValidatedLiveViewInput? =
        dispatchAction(LiveViewInputAction.Tap(x, y), successLabel = "Dispatched tap.")

    suspend fun dispatchScroll(
        x: Double,
        y: Double,
        deltaX: Double,
        deltaY: Double,
    ): ValidatedLiveViewInput? = dispatchAction(
        LiveViewInputAction.Scroll(x, y, deltaX, deltaY),
        successLabel = "Dispatched scroll.",
    )

    suspend fun sendRedactedTextInput(): ValidatedLiveViewInput? {
        val payload = _uiState.value.pendingSecureText
        wipePendingSecureText()
        val byteCount = payload.toByteArray(Charsets.UTF_8).size
        val validated = dispatchAction(
            LiveViewInputAction.TextInput(payload),
            successLabel = "Sent $byteCount bytes redacted",
        )
        if (validated != null) {
            val nowMs = nowProvider()
            _uiState.update { state ->
                state.copy(
                    keystrokeState = state.keystrokeState.copy(
                        dispatchedCount = state.keystrokeState.dispatchedCount + 1,
                        lastPayloadByteCount = byteCount,
                        lastDispatchedAtMs = nowMs,
                        isMasked = true,
                    ),
                )
            }
        }
        return validated
    }

    suspend fun sendRedactedKeyPress(key: String, down: Boolean = true): ValidatedLiveViewInput? {
        val byteCount = key.toByteArray(Charsets.UTF_8).size
        val validated = dispatchAction(
            LiveViewInputAction.KeyPress(key, down),
            successLabel = "Sent $byteCount bytes redacted",
        )
        if (validated != null) {
            val nowMs = nowProvider()
            _uiState.update { state ->
                state.copy(
                    keystrokeState = state.keystrokeState.copy(
                        dispatchedCount = state.keystrokeState.dispatchedCount + 1,
                        lastPayloadByteCount = byteCount,
                        lastDispatchedAtMs = nowMs,
                        isMasked = true,
                    ),
                )
            }
        }
        return validated
    }

    suspend fun navigateHistory(back: Boolean): ValidatedLiveViewInput? = dispatchAction(
        LiveViewInputAction.HistoryNavigate(back),
        successLabel = if (back) "Navigated back." else "Navigated forward.",
    )

    suspend fun updatePrivacyCurtain(state: PrivacyCurtainState) {
        if (!state.isClear) {
            wipePendingSecureText()
            _uiState.update { it.copy(lastValidatedInput = null) }
        }
        val sessionId = selectedSession?.sessionId ?: return
        _uiState.update { it.copy(lastError = null) }
        try {
            val updated = client.setPrivacyCurtain(sessionId, state)
            replaceLocalSession(updated)
            if (!updated.privacyCurtain.isClear || updated.telemetry.frameRedacted) {
                wipePendingSecureText()
            }
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: LiveViewDomainError) {
            handleDomainError(error, updateLoadState = error is LiveViewDomainError.Offline)
        } catch (error: Exception) {
            _uiState.update {
                it.copy(
                    feedback = LiveViewActionFeedback(
                        message = error.message ?: "Failed to update privacy curtain",
                        tone = LiveViewActionFeedback.Tone.DANGER,
                    ),
                )
            }
        }
    }

    suspend fun updateAccessMode(mode: LiveViewAccessMode) {
        if (mode == LiveViewAccessMode.OFF) {
            wipePendingSecureText()
            _uiState.update { it.copy(lastValidatedInput = null) }
        }
        val sessionId = selectedSession?.sessionId ?: return
        _uiState.update { it.copy(lastError = null) }
        try {
            val updated = client.setAccessMode(sessionId, mode)
            replaceLocalSession(updated)
            if (!updated.privacyCurtain.isClear || updated.telemetry.frameRedacted) {
                wipePendingSecureText()
            }
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: LiveViewDomainError) {
            handleDomainError(error, updateLoadState = error is LiveViewDomainError.Offline)
        } catch (error: Exception) {
            _uiState.update {
                it.copy(
                    feedback = LiveViewActionFeedback(
                        message = error.message ?: "Failed to update access mode",
                        tone = LiveViewActionFeedback.Tone.DANGER,
                    ),
                )
            }
        }
    }

    suspend fun ingestTelemetry(frame: LiveViewFrameTelemetryInput) {
        val sessionId = selectedSession?.sessionId ?: return
        _uiState.update { it.copy(lastError = null) }
        try {
            val updated = client.ingestFrameTelemetry(sessionId, frame)
            replaceLocalSession(updated)
            if (!updated.privacyCurtain.isClear || updated.telemetry.frameRedacted) {
                wipePendingSecureText()
            }
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: LiveViewDomainError) {
            handleDomainError(error, updateLoadState = error is LiveViewDomainError.Offline)
        } catch (error: Exception) {
            _uiState.update {
                it.copy(
                    feedback = LiveViewActionFeedback(
                        message = error.message ?: "Failed to ingest telemetry",
                        tone = LiveViewActionFeedback.Tone.DANGER,
                    ),
                )
            }
        }
    }

    private suspend fun dispatchAction(
        action: LiveViewInputAction,
        successLabel: String,
    ): ValidatedLiveViewInput? {
        val sessionId = selectedSession?.sessionId ?: return null
        _uiState.update { it.copy(lastError = null) }
        return try {
            val validated = client.dispatchInput(
                sessionId = sessionId,
                action = action,
                nowMs = nowProvider(),
            )
            _uiState.update {
                it.copy(
                    lastValidatedInput = if (isSensitiveInput(action)) null else validated,
                    feedback = LiveViewActionFeedback(
                        message = successLabel,
                        tone = LiveViewActionFeedback.Tone.SUCCESS,
                    ),
                )
            }
            validated
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: LiveViewDomainError) {
            if (error is LiveViewDomainError.LeaseExpired) {
                selectedSession?.let { local ->
                    replaceLocalSession(local.copy(controlLease = ControlLease.NONE))
                }
            }
            handleDomainError(error, updateLoadState = error is LiveViewDomainError.Offline)
            null
        } catch (error: Exception) {
            _uiState.update {
                it.copy(
                    feedback = LiveViewActionFeedback(
                        message = error.message ?: "Failed to dispatch live view input",
                        tone = LiveViewActionFeedback.Tone.DANGER,
                    ),
                )
            }
            null
        }
    }

    private fun isSensitiveInput(action: LiveViewInputAction): Boolean = when (action) {
        is LiveViewInputAction.TextInput, is LiveViewInputAction.KeyPress -> true
        is LiveViewInputAction.Tap,
        is LiveViewInputAction.PointerMove,
        is LiveViewInputAction.PointerDown,
        is LiveViewInputAction.PointerUp,
        is LiveViewInputAction.Scroll,
        is LiveViewInputAction.Swipe,
        is LiveViewInputAction.HistoryNavigate -> false
    }

    private fun wipePendingSecureText() {
        _uiState.update { state ->
            if (state.pendingSecureText.isNotEmpty()) state.copy(pendingSecureText = "") else state
        }
    }

    private fun replaceLocalSession(session: LiveViewSession) {
        _uiState.update { state ->
            val exists = state.sessions.any { it.sessionId == session.sessionId }
            val nextSessions = if (exists) {
                state.sessions.map { if (it.sessionId == session.sessionId) session else it }
            } else {
                state.sessions + session
            }
            state.copy(sessions = nextSessions)
        }
    }

    private fun handleDomainError(error: LiveViewDomainError, updateLoadState: Boolean) {
        _uiState.update { state ->
            if (error is LiveViewDomainError.Offline) {
                state.copy(
                    lastError = error,
                    loadState = if (updateLoadState) LiveViewLoadState.Offline(error.reason) else state.loadState,
                    feedback = LiveViewActionFeedback(
                        message = error.reason,
                        tone = LiveViewActionFeedback.Tone.WARNING,
                    ),
                )
            } else {
                state.copy(
                    lastError = error,
                    loadState = if (updateLoadState) LiveViewLoadState.Failed(error.message) else state.loadState,
                    feedback = LiveViewActionFeedback(
                        message = error.message,
                        tone = LiveViewActionFeedback.Tone.DANGER,
                    ),
                )
            }
        }
    }
}
