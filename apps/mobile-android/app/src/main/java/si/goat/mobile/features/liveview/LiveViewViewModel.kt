package si.goat.mobile.features.liveview

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * Lifecycle-aware StateFlow ViewModel for the GOAT 2 Native Android Live View surface.
 * Enforces fail-closed privacy curtain visibility, local control lease gating, atomic
 * emergency-stop latching (immune to refreshes started before or during stop), session- and
 * lease-bound paired key-down/key-up dispatch, and zero-retention keystroke redaction.
 */
class LiveViewViewModel(
    val client: LiveViewClient,
    private val nowProvider: () -> Long = { System.currentTimeMillis() },
    private val externalScope: CoroutineScope? = null,
) : ViewModel() {
    private val _uiState = MutableStateFlow(LiveViewUiState())
    val uiState: StateFlow<LiveViewUiState> = _uiState.asStateFlow()

    private val workScope: CoroutineScope
        get() = externalScope ?: viewModelScope

    private val sessionEmergencyEpochs = ConcurrentHashMap<String, AtomicLong>()
    private val emergencyStoppedSessions = ConcurrentHashMap.newKeySet<String>()
    private val activeNonEmergencyJobs = mutableSetOf<Job>()
    private val jobsLock = Any()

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
        if (!hasActiveLocalControlLease || isCurtainOverlayVisible) {
            wipePendingSecureText()
            return
        }
        _uiState.update { it.copy(pendingSecureText = text) }
    }

    // ViewModelScope launchers for UI events (survive configuration changes)

    fun launchLoad(): Job = trackNonEmergencyJob { load() }

    fun launchTakeControl(ttlMs: Long = 60_000L): Job = trackNonEmergencyJob { takeControl(ttlMs) }

    fun launchReleaseControl(): Job = trackNonEmergencyJob { releaseControl() }

    fun launchEmergencyStop(): Job = workScope.launch { emergencyStop() }

    fun launchDispatchTap(x: Double, y: Double): Job = trackNonEmergencyJob { dispatchTap(x, y) }

    fun launchDispatchScroll(x: Double, y: Double, deltaX: Double, deltaY: Double): Job =
        trackNonEmergencyJob { dispatchScroll(x, y, deltaX, deltaY) }

    fun launchSendRedactedTextInput(): Job = trackNonEmergencyJob { sendRedactedTextInput() }

    fun launchSendRedactedKeyTap(key: String): Job = trackNonEmergencyJob { sendRedactedKeyTap(key) }

    fun launchNavigateHistory(back: Boolean): Job = trackNonEmergencyJob { navigateHistory(back) }

    suspend fun load() {
        val epochSnapshot = snapshotAllEmergencyEpochs()
        _uiState.update { it.copy(loadState = LiveViewLoadState.Loading, lastError = null) }
        try {
            val loaded = client.listSessions()
            _uiState.update { state ->
                val prevSelectedId = state.selectedSession?.sessionId
                val prevLease = state.selectedSession?.controlLease
                val mergedSessions = loaded.map { incoming ->
                    val beforeEpoch = epochSnapshot[incoming.sessionId] ?: 0L
                    val stoppedLocally = incoming.sessionId in emergencyStoppedSessions
                    if (stoppedLocally || epochFor(incoming.sessionId) != beforeEpoch) {
                        state.sessions.firstOrNull { it.sessionId == incoming.sessionId }
                            ?.let { failClosedOff(it) }
                            ?: failClosedOff(incoming)
                    } else {
                        incoming
                    }
                }
                val nextSelectedId = state.selectedSessionId?.takeIf { id ->
                    mergedSessions.any { it.sessionId == id }
                } ?: mergedSessions.firstOrNull()?.sessionId
                val nextSelected = mergedSessions.firstOrNull { it.sessionId == nextSelectedId }
                val identityOrLeaseChanged = nextSelectedId != prevSelectedId ||
                    nextSelected?.controlLease?.holder != prevLease?.holder ||
                    nextSelected?.controlLease?.leaseId != prevLease?.leaseId

                val updated = state.copy(
                    sessions = mergedSessions,
                    selectedSessionId = nextSelectedId,
                    loadState = LiveViewLoadState.Loaded,
                )
                if (identityOrLeaseChanged || updated.isCurtainOverlayVisible) {
                    updated.copy(pendingSecureText = "", lastTouchIndicator = null)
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
            val changed = state.selectedSession?.sessionId != sessionId
            val next = state.copy(
                selectedSessionId = sessionId,
                lastValidatedInput = null,
                lastTouchIndicator = null,
                lastError = null,
                // Always wipe ephemeral secure text whenever session identity changes so
                // sensitive text typed for session A can NEVER be dispatched to session B.
                pendingSecureText = if (changed) "" else state.pendingSecureText,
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
        if (sessionId in emergencyStoppedSessions) {
            handleDomainError(
                LiveViewDomainError.AccessModeDenied(sessionId, LiveViewAccessMode.OFF),
                updateLoadState = false,
            )
            return
        }
        val startEpoch = epochFor(sessionId)
        _uiState.update { it.copy(lastError = null) }
        try {
            val updated = client.acquireControl(
                sessionId = sessionId,
                nowMs = nowProvider(),
                ttlMs = ttlMs,
            )
            if (sessionId in emergencyStoppedSessions || epochFor(sessionId) != startEpoch) return
            wipePendingSecureText()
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
            if (sessionId in emergencyStoppedSessions || epochFor(sessionId) != startEpoch) return
            handleDomainError(error, updateLoadState = error is LiveViewDomainError.Offline)
        } catch (error: Exception) {
            if (sessionId in emergencyStoppedSessions || epochFor(sessionId) != startEpoch) return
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
        val startEpoch = epochFor(sessionId)
        wipePendingSecureText()
        _uiState.update { it.copy(lastError = null, lastTouchIndicator = null) }
        try {
            val updated = client.releaseControl(sessionId)
            if (sessionId in emergencyStoppedSessions || epochFor(sessionId) != startEpoch) return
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
            if (sessionId in emergencyStoppedSessions || epochFor(sessionId) != startEpoch) return
            handleDomainError(error, updateLoadState = error is LiveViewDomainError.Offline)
        } catch (error: Exception) {
            if (sessionId in emergencyStoppedSessions || epochFor(sessionId) != startEpoch) return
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

    /**
     * Immediately wipes ephemeral input, latches fail-closed stopped state for the session, cancels
     * non-emergency operations, revokes control, disables live access, and engages ACCESS_OFF curtain.
     * Remains latched fail-closed against any refresh or async response until an explicit non-OFF
     * [updateAccessMode] reactivation succeeds.
     */
    suspend fun emergencyStop() {
        wipePendingSecureText()
        _uiState.update { it.copy(lastValidatedInput = null, lastTouchIndicator = null) }
        val session = selectedSession ?: return
        val sessionId = session.sessionId

        // Latch stopped state and bump epoch synchronously BEFORE any suspend point.
        emergencyStoppedSessions.add(sessionId)
        bumpEmergencyEpoch(sessionId)
        cancelNonEmergencyJobs()

        _uiState.update { it.copy(lastError = null) }

        // Fail closed locally first so UI blocks immediately even if transport fails.
        val failClosedLocal = failClosedOff(session)
        replaceLocalSession(failClosedLocal)

        try {
            val updated = client.emergencyStop(sessionId)
            bumpEmergencyEpoch(sessionId)
            replaceLocalSession(failClosedOff(updated))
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

    suspend fun dispatchTap(x: Double, y: Double): ValidatedLiveViewInput? {
        val validated = dispatchAction(LiveViewInputAction.Tap(x, y), successLabel = "Dispatched tap.")
        if (validated != null) {
            val tap = validated.clampedAction as? LiveViewInputAction.Tap
            if (tap != null) {
                recordTouchIndicator(tap.x, tap.y, "Tap")
            }
        }
        return validated
    }

    suspend fun dispatchScroll(
        x: Double,
        y: Double,
        deltaX: Double,
        deltaY: Double,
    ): ValidatedLiveViewInput? {
        val validated = dispatchAction(
            LiveViewInputAction.Scroll(x, y, deltaX, deltaY),
            successLabel = "Dispatched scroll.",
        )
        if (validated != null) {
            val scroll = validated.clampedAction as? LiveViewInputAction.Scroll
            if (scroll != null) {
                recordTouchIndicator(scroll.x, scroll.y, "Scroll")
            }
        }
        return validated
    }

    suspend fun sendRedactedTextInput(): ValidatedLiveViewInput? {
        val payload = _uiState.value.pendingSecureText
        wipePendingSecureText()
        val byteCount = payload.toByteArray(Charsets.UTF_8).size
        val validated = dispatchAction(
            LiveViewInputAction.TextInput(payload),
            successLabel = "Sent $byteCount bytes redacted",
        )
        if (validated != null) {
            recordRedactedKeystroke(byteCount)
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
            recordRedactedKeystroke(byteCount)
        }
        return validated
    }

    /**
     * Dispatches a complete key tap (`down = true` followed by matching `down = false`) strictly
     * bound to the original session ID and control lease ID. Even if the coroutine is cancelled
     * while `down = true` is awaiting or if the user switches sessions mid-tap, `down = false` is
     * dispatched to the original session under [NonCancellable] so remote keys never stay stuck.
     */
    suspend fun sendRedactedKeyTap(key: String): ValidatedLiveViewInput? {
        val targetSession = selectedSession ?: return null
        val targetSessionId = targetSession.sessionId
        val boundLeaseId = targetSession.controlLease.leaseId
        val startEpoch = epochFor(targetSessionId)
        val nowMs = nowProvider()

        val localViolation = checkLocalDispatchPreconditions(targetSession, nowMs)
        if (localViolation != null) {
            if (localViolation is LiveViewDomainError.LeaseExpired) {
                replaceLocalSession(targetSession.copy(controlLease = ControlLease.NONE))
                wipePendingSecureText()
            }
            handleDomainError(localViolation, updateLoadState = false)
            return null
        }

        val byteCount = key.toByteArray(Charsets.UTF_8).size
        var downDispatched = false
        var downRejectedByError = false
        var downResult: ValidatedLiveViewInput? = null
        var upResult: ValidatedLiveViewInput? = null

        try {
            downDispatched = true
            downResult = dispatchAction(
                action = LiveViewInputAction.KeyPress(key, down = true),
                successLabel = "Sent $byteCount bytes redacted",
                targetSessionId = targetSessionId,
                expectedLeaseId = boundLeaseId,
            )
            if (downResult == null) {
                downRejectedByError = true
            }
        } finally {
            if (downDispatched &&
                !downRejectedByError &&
                targetSessionId !in emergencyStoppedSessions &&
                epochFor(targetSessionId) == startEpoch
            ) {
                withContext(NonCancellable) {
                    upResult = dispatchAction(
                        action = LiveViewInputAction.KeyPress(key, down = false),
                        successLabel = "Sent $byteCount bytes redacted",
                        targetSessionId = targetSessionId,
                        expectedLeaseId = boundLeaseId,
                    )
                }
            }
            if (downResult != null) {
                recordRedactedKeystroke(byteCount)
            }
        }
        return upResult ?: downResult
    }

    suspend fun navigateHistory(back: Boolean): ValidatedLiveViewInput? = dispatchAction(
        LiveViewInputAction.HistoryNavigate(back),
        successLabel = if (back) "Navigated back." else "Navigated forward.",
    )

    suspend fun updatePrivacyCurtain(state: PrivacyCurtainState) {
        if (!state.isClear) {
            wipePendingSecureText()
            _uiState.update { it.copy(lastValidatedInput = null, lastTouchIndicator = null) }
        }
        val sessionId = selectedSession?.sessionId ?: return
        if (sessionId in emergencyStoppedSessions && state.isClear) return
        val startEpoch = epochFor(sessionId)
        _uiState.update { it.copy(lastError = null) }
        try {
            val updated = client.setPrivacyCurtain(sessionId, state)
            if (sessionId in emergencyStoppedSessions || epochFor(sessionId) != startEpoch) return
            replaceLocalSession(updated)
            if (!updated.privacyCurtain.isClear || updated.telemetry.frameRedacted) {
                wipePendingSecureText()
            }
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: LiveViewDomainError) {
            if (epochFor(sessionId) != startEpoch) return
            handleDomainError(error, updateLoadState = error is LiveViewDomainError.Offline)
        } catch (error: Exception) {
            if (epochFor(sessionId) != startEpoch) return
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
            _uiState.update { it.copy(lastValidatedInput = null, lastTouchIndicator = null) }
        }
        val sessionId = selectedSession?.sessionId ?: return
        val startEpoch = epochFor(sessionId)
        _uiState.update { it.copy(lastError = null) }
        try {
            val updated = client.setAccessMode(sessionId, mode)
            if (epochFor(sessionId) != startEpoch) return
            if (mode == LiveViewAccessMode.OFF) {
                emergencyStoppedSessions.add(sessionId)
            } else if (updated.accessMode != LiveViewAccessMode.OFF) {
                // Explicit verified host reactivation clears the local emergency-stop latch.
                emergencyStoppedSessions.remove(sessionId)
            }
            replaceLocalSession(updated)
            if (!updated.privacyCurtain.isClear || updated.telemetry.frameRedacted) {
                wipePendingSecureText()
            }
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: LiveViewDomainError) {
            if (epochFor(sessionId) != startEpoch) return
            handleDomainError(error, updateLoadState = error is LiveViewDomainError.Offline)
        } catch (error: Exception) {
            if (epochFor(sessionId) != startEpoch) return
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
        if (sessionId in emergencyStoppedSessions) return
        val startEpoch = epochFor(sessionId)
        _uiState.update { it.copy(lastError = null) }
        try {
            val updated = client.ingestFrameTelemetry(sessionId, frame)
            if (sessionId in emergencyStoppedSessions || epochFor(sessionId) != startEpoch) return
            replaceLocalSession(updated)
            if (!updated.privacyCurtain.isClear || updated.telemetry.frameRedacted) {
                wipePendingSecureText()
            }
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: LiveViewDomainError) {
            if (sessionId in emergencyStoppedSessions || epochFor(sessionId) != startEpoch) return
            handleDomainError(error, updateLoadState = error is LiveViewDomainError.Offline)
        } catch (error: Exception) {
            if (sessionId in emergencyStoppedSessions || epochFor(sessionId) != startEpoch) return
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
        targetSessionId: String? = null,
        expectedLeaseId: String? = null,
    ): ValidatedLiveViewInput? {
        val session = if (targetSessionId != null) {
            _uiState.value.sessions.firstOrNull { it.sessionId == targetSessionId }
        } else {
            selectedSession
        } ?: return null
        val sessionId = session.sessionId
        val startEpoch = epochFor(sessionId)
        val nowMs = nowProvider()

        if (sessionId in emergencyStoppedSessions) {
            handleDomainError(
                LiveViewDomainError.AccessModeDenied(sessionId, LiveViewAccessMode.OFF),
                updateLoadState = false,
            )
            return null
        }

        // Fail-closed local gate: never dispatch pointer/keyboard RPCs unless streaming,
        // accessMode == CONTROL, privacy curtain is verified clear, and local lease is active.
        val localViolation = checkLocalDispatchPreconditions(session, nowMs)
        if (localViolation != null) {
            if (localViolation is LiveViewDomainError.LeaseExpired) {
                replaceLocalSession(session.copy(controlLease = ControlLease.NONE))
                wipePendingSecureText()
            }
            handleDomainError(localViolation, updateLoadState = false)
            return null
        }
        if (expectedLeaseId != null && session.controlLease.leaseId != expectedLeaseId) {
            handleDomainError(
                LiveViewDomainError.ControlLeaseRequired(sessionId, session.controlLease.holder),
                updateLoadState = false,
            )
            return null
        }

        _uiState.update { it.copy(lastError = null) }
        return try {
            val validated = if (expectedLeaseId != null) {
                client.dispatchInput(
                    sessionId = sessionId,
                    action = action,
                    nowMs = nowMs,
                    expectedLeaseId = expectedLeaseId,
                )
            } else {
                client.dispatchInput(
                    sessionId = sessionId,
                    action = action,
                    nowMs = nowMs,
                )
            }
            if (sessionId in emergencyStoppedSessions || epochFor(sessionId) != startEpoch) return null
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
            if (sessionId in emergencyStoppedSessions || epochFor(sessionId) != startEpoch) return null
            applyFailClosedDomainRejection(sessionId, error)
            handleDomainError(error, updateLoadState = error is LiveViewDomainError.Offline)
            null
        } catch (error: Exception) {
            if (sessionId in emergencyStoppedSessions || epochFor(sessionId) != startEpoch) return null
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

    private fun checkLocalDispatchPreconditions(
        session: LiveViewSession,
        nowMs: Long,
    ): LiveViewDomainError? {
        val sessionId = session.sessionId
        if (session.status != LiveViewSessionStatus.STREAMING) {
            return LiveViewDomainError.SessionInactive(sessionId)
        }
        if (session.accessMode != LiveViewAccessMode.CONTROL) {
            return LiveViewDomainError.AccessModeDenied(sessionId, session.accessMode)
        }
        session.privacyCurtain.engagedReason?.let { reason ->
            return LiveViewDomainError.PrivacyCurtainActive(sessionId, reason)
        }
        if (session.telemetry.frameRedacted ||
            session.telemetry.framesReceived <= 0L ||
            session.telemetry.viewportWidth <= 0 ||
            session.telemetry.viewportHeight <= 0
        ) {
            return LiveViewDomainError.PrivacyCurtainActive(
                sessionId,
                PrivacyCurtainReason.AWAITING_VERIFICATION,
            )
        }
        if (session.controlLease.holder != ControlLeaseHolder.LOCAL_OPERATOR ||
            session.controlLease.leaseId.isNullOrBlank()
        ) {
            return LiveViewDomainError.ControlLeaseRequired(sessionId, session.controlLease.holder)
        }
        if (!session.controlLease.isActive(nowMs)) {
            return LiveViewDomainError.LeaseExpired(sessionId)
        }
        return null
    }

    private fun recordRedactedKeystroke(byteCount: Int) {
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

    private fun recordTouchIndicator(x: Double, y: Double, label: String) {
        val session = selectedSession ?: return
        val w = session.telemetry.viewportWidth.coerceAtLeast(1).toDouble()
        val h = session.telemetry.viewportHeight.coerceAtLeast(1).toDouble()
        val nx = (x / w).toFloat().coerceIn(0f, 1f)
        val ny = (y / h).toFloat().coerceIn(0f, 1f)
        _uiState.update {
            it.copy(lastTouchIndicator = LiveViewTouchIndicator(nx, ny, label))
        }
    }

    private fun failClosedOff(session: LiveViewSession): LiveViewSession = session.copy(
        controlLease = ControlLease.NONE,
        accessMode = LiveViewAccessMode.OFF,
        privacyCurtain = PrivacyCurtainState.Engaged(PrivacyCurtainReason.ACCESS_OFF),
        telemetry = session.telemetry.copy(frameRedacted = true),
    )

    private fun epochFor(sessionId: String): Long =
        sessionEmergencyEpochs.computeIfAbsent(sessionId) { AtomicLong(0L) }.get()

    private fun bumpEmergencyEpoch(sessionId: String): Long =
        sessionEmergencyEpochs.computeIfAbsent(sessionId) { AtomicLong(0L) }.incrementAndGet()

    private fun snapshotAllEmergencyEpochs(): Map<String, Long> =
        sessionEmergencyEpochs.entries.associate { (k, v) -> k to v.get() }

    private fun trackNonEmergencyJob(block: suspend () -> Unit): Job {
        val job = workScope.launch(start = CoroutineStart.LAZY) { block() }
        synchronized(jobsLock) { activeNonEmergencyJobs.add(job) }
        job.invokeOnCompletion {
            synchronized(jobsLock) { activeNonEmergencyJobs.remove(job) }
        }
        job.start()
        return job
    }

    private fun cancelNonEmergencyJobs() {
        val toCancel = synchronized(jobsLock) {
            val copy = activeNonEmergencyJobs.toList()
            activeNonEmergencyJobs.clear()
            copy
        }
        toCancel.forEach { it.cancel() }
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

    private fun applyFailClosedDomainRejection(sessionId: String, error: LiveViewDomainError) {
        val local = _uiState.value.sessions.firstOrNull { it.sessionId == sessionId } ?: return
        when (error) {
            is LiveViewDomainError.PrivacyCurtainActive -> {
                replaceLocalSession(
                    local.copy(
                        controlLease = ControlLease.NONE,
                        privacyCurtain = PrivacyCurtainState.Engaged(error.reason),
                        telemetry = local.telemetry.copy(frameRedacted = true),
                    ),
                )
                wipePendingSecureText()
                _uiState.update { it.copy(lastTouchIndicator = null, lastValidatedInput = null) }
            }

            is LiveViewDomainError.AccessModeDenied -> {
                val revoked = if (error.mode == LiveViewAccessMode.OFF) {
                    emergencyStoppedSessions.add(sessionId)
                    failClosedOff(local)
                } else {
                    local.copy(
                        accessMode = error.mode,
                        controlLease = ControlLease.NONE,
                    )
                }
                replaceLocalSession(revoked)
                wipePendingSecureText()
                _uiState.update { it.copy(lastTouchIndicator = null, lastValidatedInput = null) }
            }

            is LiveViewDomainError.LeaseExpired -> {
                replaceLocalSession(local.copy(controlLease = ControlLease.NONE))
                wipePendingSecureText()
            }

            is LiveViewDomainError.ControlLeaseRequired -> {
                if (error.holder != ControlLeaseHolder.LOCAL_OPERATOR) {
                    replaceLocalSession(local.copy(controlLease = ControlLease.NONE))
                    wipePendingSecureText()
                }
            }

            else -> Unit
        }
    }

    private fun replaceLocalSession(session: LiveViewSession) {
        _uiState.update { state ->
            val prevSelected = state.selectedSession
            val exists = state.sessions.any { it.sessionId == session.sessionId }
            val nextSessions = if (exists) {
                state.sessions.map { if (it.sessionId == session.sessionId) session else it }
            } else {
                state.sessions + session
            }
            val leaseChanged = prevSelected != null &&
                prevSelected.sessionId == session.sessionId &&
                (prevSelected.controlLease.holder != session.controlLease.holder ||
                    prevSelected.controlLease.leaseId != session.controlLease.leaseId)
            val next = state.copy(sessions = nextSessions)
            if (leaseChanged || next.isCurtainOverlayVisible) {
                next.copy(pendingSecureText = "")
            } else {
                next
            }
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

    companion object {
        fun factory(
            client: LiveViewClient,
            nowProvider: () -> Long = { System.currentTimeMillis() },
        ): ViewModelProvider.Factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T {
                require(modelClass.isAssignableFrom(LiveViewViewModel::class.java)) {
                    "Unsupported ViewModel class: ${modelClass.name}"
                }
                return LiveViewViewModel(client = client, nowProvider = nowProvider) as T
            }
        }
    }
}
