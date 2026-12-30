package si.goat.mobile.features.voice

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.features.voice.live.LiveVoiceCallStore

internal interface VoiceSessionHandle {
    val currentPhase: VoicePhase
    fun stopAndCommit()
    fun cancel()
    fun retry()
    fun onAppBackground()
    fun dispose()
}

internal data class VoiceSessionTarget(
    val ownerKey: String,
    val transcriber: VoiceTranscriber?,
    val locale: String,
    val location: VoiceLocation,
    val label: String?,
)

/**
 * Single app-root dictation session owned by [GlobalVoiceInputRegistry], aligned with RN
 * `VoiceInputProvider.tsx:64-90,178-207`, `voiceInputSession.ts:52-98`, and
 * `packages/client-runtime/src/voice-input/controller.ts:193-518`.
 *
 * Leaving a thread screen does not stop or dispose this session; the session resolves the owning
 * composer's [VoiceDraftBinding] through [GlobalVoiceInputRegistry] at start and commit time.
 */
internal class HostedVoiceInputSession(
    private val registry: GlobalVoiceInputRegistry,
    private val teardownScope: CoroutineScope,
) : VoiceSessionHandle {
    private val _state = MutableStateFlow(VoiceInputState())

    override val currentPhase: VoicePhase
        get() = _state.value.phase

    private var pendingOperations = 0

    @Volatile
    private var operationToken: Int = 0

    @Volatile
    private var capturedDraft: VoiceDraftSnapshot? = null

    @Volatile
    private var currentTarget: VoiceSessionTarget? = null

    @Volatile
    private var pendingSendOp: Int = -1

    @Volatile
    private var pendingSendOwnerKey: String? = null

    @Volatile
    private var pendingSendAction: (() -> Unit)? = null

    @Volatile
    private var activePrewarmJob: Job? = null

    fun start(target: VoiceSessionTarget) {
        val phase = _state.value.phase
        if (phase != VoicePhase.IDLE && phase != VoicePhase.ERROR) return
        if (registry.isAnotherSessionActive(this)) return
        // A live call owns the microphone (RN `VoiceInputProvider.tsx:78,86`).
        if (LiveVoiceCallStore.Default.call.value?.controller?.snapshot?.value?.isActive == true) {
            currentTarget = target
            enterErrorWithoutActiveLock(VoiceInputMessages.CALL_HAS_MICROPHONE, VoiceErrorAction.RETRY)
            return
        }
        clearPendingSend()

        val initiating = registry.resolveDraft(target.ownerKey)?.capture()
        if (initiating == null) {
            currentTarget = target
            enterErrorWithoutActiveLock(VoiceInputMessages.DRAFT_UNAVAILABLE, VoiceErrorAction.RETRY)
            return
        }

        val op = ++operationToken
        val preparingState = VoiceInputState(
            phase = VoicePhase.PREPARING,
            error = null,
            errorAction = null,
            location = target.location,
            elapsedSeconds = 0.0,
            level = 0.0,
        )
        if (
            !registry.acquire(
                handle = this,
                state = preparingState,
                ownerKey = target.ownerKey,
                label = target.label,
                isAvailable = target.transcriber != null,
            )
        ) {
            return
        }
        currentTarget = target
        _state.value = preparingState
        launchOperation {
            try {
                runStart(op, target, initiating)
            } catch (error: CancellationException) {
                throw error
            } catch (_: Throwable) {
                if (isCurrent(op)) enterError(VoiceInputMessages.START_FAILED, VoiceErrorAction.RETRY)
            } finally {
                recoverStuckStart(op)
            }
        }
    }

    override fun stopAndCommit() {
        if (_state.value.phase != VoicePhase.RECORDING) return
        clearPendingSend()
        finishRecording()
    }

    fun stopForOwner(ownerKey: String) {
        if (currentTarget?.ownerKey != ownerKey) return
        stopAndCommit()
    }

    fun stopAndSendForOwner(ownerKey: String, send: () -> Unit) {
        if (currentTarget?.ownerKey != ownerKey) return
        if (_state.value.phase != VoicePhase.RECORDING) return
        armPendingSend(operationToken, ownerKey, send)
        finishRecording()
    }

    fun onOwnerFocusChanged(ownerKey: String, focused: Boolean) {
        if (!focused && pendingSendOwnerKey == ownerKey) {
            clearPendingSend()
        }
    }

    fun cancelForOwner(ownerKey: String) {
        if (currentTarget?.ownerKey != ownerKey) return
        cancel()
    }

    override fun cancel() {
        clearPendingSend()
        cancelPrewarm()
        when (_state.value.phase) {
            VoicePhase.IDLE -> return
            VoicePhase.ERROR -> enterIdle()
            VoicePhase.PREPARING, VoicePhase.TRANSCRIBING -> {
                operationToken += 1
                enterIdle()
            }
            VoicePhase.RECORDING -> {
                operationToken += 1
                val active = currentTarget?.transcriber
                if (active != null) {
                    launchOperation { stopRecorder(active) }
                }
                enterIdle()
            }
        }
    }

    override fun retry() {
        val target = currentTarget ?: return
        start(target)
    }

    override fun onAppBackground() {
        clearPendingSend()
        cancelPrewarm()
        when (_state.value.phase) {
            VoicePhase.PREPARING -> {
                operationToken += 1
                enterError(VoiceInputMessages.BACKGROUND, VoiceErrorAction.RETRY)
            }
            VoicePhase.RECORDING -> {
                operationToken += 1
                val active = currentTarget?.transcriber
                if (active != null) {
                    launchOperation { stopRecorder(active) }
                }
                enterError(VoiceInputMessages.INTERRUPTED, VoiceErrorAction.RETRY)
            }
            else -> Unit
        }
    }

    override fun dispose() {
        clearPendingSend()
        cancelPrewarm()
        operationToken += 1
        if (_state.value.phase == VoicePhase.RECORDING) {
            currentTarget?.transcriber?.let { active -> launchOperation { stopRecorder(active) } }
        }
        val clearedOwner = currentTarget?.ownerKey
        currentTarget = null
        capturedDraft = null
        _state.value = VoiceInputState()
        registry.publish(
            handle = this,
            state = _state.value,
            ownerKey = null,
            label = null,
            isAvailable = false,
        )
        if (pendingOperations == 0) registry.releaseActive(this)
        if (clearedOwner != null) registry.onOwnerReturnedIdle(clearedOwner)
    }

    fun onElapsedForOwner(ownerKey: String, seconds: Double) {
        if (currentTarget?.ownerKey != ownerKey) return
        if (_state.value.phase == VoicePhase.IDLE) return
        _state.update { it.copy(elapsedSeconds = seconds) }
        publishState()
    }

    fun onMeterForOwner(ownerKey: String, db: Double?) {
        if (currentTarget?.ownerKey != ownerKey) return
        if (_state.value.phase == VoicePhase.IDLE) return
        _state.update { it.copy(level = voiceMeterLevel(db)) }
        publishState()
    }

    private suspend fun runStart(op: Int, target: VoiceSessionTarget, initiating: VoiceDraftSnapshot) {
        val active = target.transcriber
        try {
            if (active == null) {
                if (isCurrent(op)) enterError(VoiceInputMessages.NOT_AVAILABLE, null)
                return
            }
            val permission = active.requestPermission()
            if (!isCurrent(op)) return
            if (!permission.granted) {
                val action = if (permission.canAskAgain) VoiceErrorAction.RETRY else VoiceErrorAction.SETTINGS
                enterError(VoiceInputMessages.MIC_REQUIRED, action)
                return
            }
            try {
                if (active.preparesInParallel) {
                    active.checkPreconditions(target.locale)
                    cancelPrewarm()
                    // Fire remote `/api/voice/prewarm` non-blocking in parallel so mic startup is never stalled up to 10s.
                    activePrewarmJob = teardownScope.launch {
                        runCatching { active.prepare(target.locale) }
                    }
                } else {
                    active.prepare(target.locale)
                }
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                if (isCurrent(op)) enterError(preparationMessage(error), VoiceErrorAction.RETRY)
                return
            }
            if (!isCurrent(op)) return
            val recaptured = registry.resolveDraft(target.ownerKey)?.capture()
            if (recaptured == null || recaptured.ownerKey != initiating.ownerKey) {
                if (isCurrent(op)) enterError(VoiceInputMessages.DRAFT_UNAVAILABLE, VoiceErrorAction.RETRY)
                return
            }
            capturedDraft = recaptured
            active.setMeterListener { db ->
                // The recorder has a thread of its own, and the session's state belongs to this one.
                teardownScope.launch { if (isCurrent(op) && currentPhase == VoicePhase.RECORDING) onMeterForOwner(target.ownerKey, db) }
            }
            try {
                active.record(VOICE_RECORDING_LIMIT_SECONDS)
            } catch (error: CancellationException) {
                throw error
            } catch (_: Exception) {
                if (isCurrent(op)) enterError(VoiceInputMessages.START_FAILED, VoiceErrorAction.RETRY)
                return
            }
            if (!isCurrent(op)) {
                stopRecorder(active)
                return
            }
            _state.update {
                it.copy(
                    phase = VoicePhase.RECORDING,
                    error = null,
                    errorAction = null,
                    location = target.location,
                )
            }
            publishState()
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            if (isCurrent(op)) enterError(VoiceInputMessages.START_FAILED, VoiceErrorAction.RETRY)
        }
    }

    private fun finishRecording() {
        val op = operationToken
        val target = currentTarget
        val captured = capturedDraft
        val active = target?.transcriber
        _state.update {
            it.copy(
                phase = VoicePhase.TRANSCRIBING,
                error = null,
                errorAction = null,
                location = target?.location ?: it.location,
            )
        }
        publishState()
        if (active == null) {
            clearPendingSend()
            if (isCurrent(op)) enterError(VoiceInputMessages.FINISH_FAILED, VoiceErrorAction.RETRY)
            return
        }
        launchOperation {
            var uri: String? = null
            var sendAfterFinish: (() -> Unit)? = null
            try {
                uri = try {
                    active.stop()
                } catch (error: CancellationException) {
                    throw error
                } catch (_: Exception) {
                    null
                }
                if (!isCurrent(op)) return@launchOperation
                if (uri == null || captured == null) {
                    clearPendingSend()
                    enterError(VoiceInputMessages.FINISH_FAILED, VoiceErrorAction.RETRY)
                    return@launchOperation
                }
                val transcript = try {
                    active.transcribe(uri, target.locale)
                } catch (error: CancellationException) {
                    throw error
                } catch (error: Exception) {
                    clearPendingSend()
                    if (isCurrent(op)) enterError(transcriptionMessage(error), VoiceErrorAction.RETRY)
                    return@launchOperation
                }
                if (!isCurrent(op)) return@launchOperation
                val currentDraft = registry.resolveDraft(target.ownerKey)
                val currentSnapshot = currentDraft?.capture()
                when (val commit = resolveVoiceTranscriptCommit(captured, currentSnapshot, transcript, target.locale)) {
                    is VoiceTranscriptCommit.Committed -> {
                        val commitTarget = registry.resolveDraft(target.ownerKey)
                        if (commitTarget == null) {
                            clearPendingSend()
                            enterError(VoiceInputMessages.STALE, VoiceErrorAction.RETRY)
                        } else {
                            commitTarget.commit(commit.text, commit.caret)
                            if (isCurrent(op)) {
                                sendAfterFinish = consumePendingSend(op, target.ownerKey)
                                enterIdle()
                            }
                        }
                    }
                    VoiceTranscriptCommit.Stale -> {
                        clearPendingSend()
                        enterError(VoiceInputMessages.STALE, VoiceErrorAction.RETRY)
                    }
                    VoiceTranscriptCommit.Empty -> {
                        clearPendingSend()
                        enterError(VoiceInputMessages.NO_SPEECH, VoiceErrorAction.RETRY)
                    }
                }
            } catch (error: CancellationException) {
                throw error
            } catch (_: Throwable) {
                clearPendingSend()
                if (isCurrent(op)) enterError(VoiceInputMessages.FINISH_FAILED, VoiceErrorAction.RETRY)
            } finally {
                try {
                    recoverStuckFinish(op)
                } finally {
                    releaseRecording(active, uri)
                }
            }
            sendAfterFinish?.invoke()
        }
    }

    private suspend fun stopRecorder(active: VoiceTranscriber) {
        var uri: String? = null
        try {
            uri = active.stop()
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            uri = null
        } finally {
            releaseRecording(active, uri)
        }
    }

    private fun releaseRecording(active: VoiceTranscriber, uri: String?) {
        try {
            active.setMeterListener(null)
            active.release(uri)
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
        }
    }

    private fun preparationMessage(error: Throwable): Wave11FText {
        val coded = error as? VoiceTranscriptionException
        if (coded?.code == "voice-operation-busy" || error.message == "voice-operation-busy") {
            return VoiceInputMessages.BUSY
        }
        if (coded?.code == "unsupported-locale") return VoiceInputMessages.UNSUPPORTED_LOCALE
        return VoiceInputMessages.PREPARE_FAILED
    }

    private fun transcriptionMessage(error: Throwable): Wave11FText {
        val coded = error as? VoiceTranscriptionException
        if (coded?.code == "voice-operation-busy" || error.message == "voice-operation-busy") {
            return VoiceInputMessages.BUSY
        }
        return VoiceInputMessages.TRANSCRIBE_FAILED
    }

    private fun enterIdle() {
        val clearedOwner = currentTarget?.ownerKey
        capturedDraft = null
        _state.value = VoiceInputState()
        publishState()
        if (pendingOperations == 0) registry.releaseActive(this)
        if (clearedOwner != null) registry.onOwnerReturnedIdle(clearedOwner)
    }

    private fun enterError(message: Wave11FText, action: VoiceErrorAction?) {
        capturedDraft = null
        _state.update { it.copy(phase = VoicePhase.ERROR, error = message, errorAction = action) }
        publishState()
        if (pendingOperations == 0) registry.releaseActive(this)
    }

    private fun enterErrorWithoutActiveLock(message: Wave11FText, action: VoiceErrorAction?) {
        capturedDraft = null
        val target = currentTarget
        _state.update { it.copy(phase = VoicePhase.ERROR, error = message, errorAction = action) }
        registry.publishErrorIfIdle(
            handle = this,
            state = _state.value,
            ownerKey = target?.ownerKey,
            label = target?.label,
            isAvailable = target?.transcriber != null,
        )
    }

    private fun isCurrent(op: Int): Boolean = op == operationToken

    private fun recoverStuckStart(op: Int) {
        if (isCurrent(op) && _state.value.phase == VoicePhase.PREPARING) {
            enterError(VoiceInputMessages.START_FAILED, VoiceErrorAction.RETRY)
        }
    }

    private fun recoverStuckFinish(op: Int) {
        if (isCurrent(op) && _state.value.phase == VoicePhase.TRANSCRIBING) {
            enterError(VoiceInputMessages.FINISH_FAILED, VoiceErrorAction.RETRY)
        }
    }

    private fun launchOperation(block: suspend () -> Unit) {
        pendingOperations += 1
        teardownScope.launch {
            try {
                block()
            } finally {
                pendingOperations -= 1
                if (pendingOperations == 0 && (_state.value.phase == VoicePhase.IDLE || _state.value.phase == VoicePhase.ERROR)) {
                    registry.releaseActive(this@HostedVoiceInputSession)
                }
            }
        }
    }

    private fun publishState() {
        val target = currentTarget
        registry.publish(
            handle = this,
            state = _state.value,
            ownerKey = target?.ownerKey,
            label = target?.label,
            isAvailable = target?.transcriber != null,
        )
    }

    private fun armPendingSend(op: Int, ownerKey: String, action: () -> Unit) {
        pendingSendOp = op
        pendingSendOwnerKey = ownerKey
        pendingSendAction = action
    }

    private fun consumePendingSend(op: Int, ownerKey: String): (() -> Unit)? {
        val action = if (pendingSendOp == op && pendingSendOwnerKey == ownerKey) pendingSendAction else null
        clearPendingSend()
        return action
    }

    private fun clearPendingSend() {
        pendingSendOp = -1
        pendingSendOwnerKey = null
        pendingSendAction = null
    }

    private fun cancelPrewarm() {
        activePrewarmJob?.cancel()
        activePrewarmJob = null
    }
}
