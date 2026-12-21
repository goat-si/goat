package si.goat.mobile.features.voice

import androidx.lifecycle.ViewModel
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.liveview.overlay.Wave11FText

/**
 * Standalone / root-scoped dictation controller. Production Android has no transcriber
 * (apps/mobile/src/native/voiceTranscription.ts returns null), so start lands on NOT_AVAILABLE.
 * One process-wide session is held from a successful acquire until this VM enters IDLE or ERROR.
 *
 * Clearing this [ViewModel]'s store tears down its recorder (matching RN `VoiceInputProvider.tsx`
 * app-root unmount). Per-thread composers must NOT allocate a per-thread [VoiceInputViewModel];
 * they bind to [GlobalVoiceInputRegistry] via [VoiceComposerController] or the ownerKey overload
 * of [VoiceInputBar] so active recording survives navigation and stays controllable in
 * [EdgeDictationPill].
 */
class VoiceInputViewModel(
    private val transcriber: VoiceTranscriber?,
    private val draft: VoiceDraftBinding,
    private val locale: String = "auto",
    private val location: VoiceLocation = VoiceLocation.ThisDevice,
    private val teardownScope: CoroutineScope = applicationScope,
    private val onSend: (() -> Unit)? = null,
    private val label: String? = null,
    private val registry: GlobalVoiceInputRegistry = GlobalVoiceInputRegistry.Default,
) : ViewModel(), VoiceSessionHandle {
    private val _state = MutableStateFlow(VoiceInputState())
    val state: StateFlow<VoiceInputState> = _state.asStateFlow()

    override val currentPhase: VoicePhase
        get() = _state.value.phase

    val isAvailable: Boolean
        get() = resolveVoiceInputAvailability(
            hasTranscriber = transcriber != null,
            otherSessionActive = isAnotherSessionActive(),
        )

    private var pendingOperations = 0

    @Volatile
    private var operationToken: Int = 0

    @Volatile
    private var capturedDraft: VoiceDraftSnapshot? = null

    @Volatile
    private var activeOwnerKey: String? = null

    @Volatile
    private var pendingSendOp: Int = -1

    @Volatile
    private var pendingSendAction: (() -> Unit)? = null

    fun start() {
        val phase = _state.value.phase
        if (phase != VoicePhase.IDLE && phase != VoicePhase.ERROR) return
        clearPendingSend()
        val initiating = draft.capture()
        if (initiating == null) {
            enterError(VoiceInputMessages.DRAFT_UNAVAILABLE, VoiceErrorAction.RETRY)
            return
        }
        val op = ++operationToken
        activeOwnerKey = initiating.ownerKey
        val preparingState = _state.value.copy(
            phase = VoicePhase.PREPARING,
            error = null,
            errorAction = null,
            location = location,
            elapsedSeconds = 0.0,
            level = 0.0,
        )
        _state.value = preparingState
        if (!acquireSession(preparingState, initiating.ownerKey)) {
            activeOwnerKey = null
            enterError(VoiceInputMessages.ALREADY_ACTIVE, VoiceErrorAction.RETRY)
            return
        }
        launchOperation {
            try {
                runStart(op, initiating)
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

    /**
     * Finish dictation and send the composer draft with the committed transcript once idle.
     * Matches RN ThreadComposer.tsx:725-727, 1171-1178 and useVoiceInputController.ts:98-109.
     */
    fun stopAndSend(send: (() -> Unit)? = onSend) {
        if (_state.value.phase != VoicePhase.RECORDING || send == null) return
        armPendingSend(operationToken, send)
        finishRecording()
    }

    private fun finishRecording() {
        val op = operationToken
        val captured = capturedDraft
        val active = transcriber
        _state.update {
            it.copy(
                phase = VoicePhase.TRANSCRIBING,
                error = null,
                errorAction = null,
                location = location,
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
                    active.transcribe(uri, locale)
                } catch (error: CancellationException) {
                    throw error
                } catch (error: Exception) {
                    clearPendingSend()
                    if (isCurrent(op)) enterError(transcriptionMessage(error), VoiceErrorAction.RETRY)
                    return@launchOperation
                }
                if (!isCurrent(op)) return@launchOperation
                when (val commit = resolveVoiceTranscriptCommit(captured, draft.capture(), transcript, locale)) {
                    is VoiceTranscriptCommit.Committed -> {
                        draft.commit(commit.text, commit.caret)
                        if (isCurrent(op)) {
                            sendAfterFinish = consumePendingSend(op)
                            enterIdle()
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

    fun setOwnerFocused(focused: Boolean, ownerKey: String? = null) {
        if (!focused) {
            clearPendingSend()
        }
        val resolvedKey = ownerKey ?: activeOwnerKey ?: draft.capture()?.ownerKey
        if (resolvedKey != null) {
            registry.setOwnerFocused(resolvedKey, focused)
        }
    }

    override fun cancel() {
        clearPendingSend()
        when (_state.value.phase) {
            VoicePhase.IDLE -> return
            VoicePhase.ERROR -> enterIdle()
            VoicePhase.PREPARING, VoicePhase.TRANSCRIBING -> {
                operationToken += 1
                enterIdle()
            }
            VoicePhase.RECORDING -> {
                operationToken += 1
                val active = transcriber
                if (active != null) {
                    launchOperation { stopRecorder(active) }
                }
                enterIdle()
            }
        }
    }

    override fun retry() {
        start()
    }

    override fun onAppBackground() {
        clearPendingSend()
        when (_state.value.phase) {
            VoicePhase.PREPARING -> {
                operationToken += 1
                enterError(VoiceInputMessages.BACKGROUND, VoiceErrorAction.RETRY)
            }
            VoicePhase.RECORDING -> {
                operationToken += 1
                val active = transcriber
                if (active != null) {
                    launchOperation { stopRecorder(active) }
                }
                enterError(VoiceInputMessages.INTERRUPTED, VoiceErrorAction.RETRY)
            }
            else -> Unit
        }
    }

    fun onOwnerChanged() {
        if (_state.value.phase == VoicePhase.IDLE) return
        cancel()
    }

    fun onElapsed(seconds: Double) {
        _state.update { it.copy(elapsedSeconds = seconds) }
        publishState()
    }

    fun onMeter(db: Double?) {
        _state.update { it.copy(level = voiceMeterLevel(db)) }
        publishState()
    }

    override fun dispose() {
        onCleared()
    }

    override fun onCleared() {
        clearPendingSend()
        operationToken += 1
        if (_state.value.phase == VoicePhase.RECORDING) {
            transcriber?.let { active -> launchOperation { stopRecorder(active) } }
        }
        enterIdle()
        super.onCleared()
    }

    private suspend fun runStart(op: Int, initiating: VoiceDraftSnapshot) {
        val active = transcriber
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
                active.prepare(locale)
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                if (isCurrent(op)) enterError(preparationMessage(error), VoiceErrorAction.RETRY)
                return
            }
            if (!isCurrent(op)) return
            val recaptured = draft.capture()
            if (recaptured == null || recaptured.ownerKey != initiating.ownerKey) {
                if (isCurrent(op)) enterError(VoiceInputMessages.DRAFT_UNAVAILABLE, VoiceErrorAction.RETRY)
                return
            }
            capturedDraft = recaptured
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
                    location = location,
                )
            }
            publishState()
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            if (isCurrent(op)) enterError(VoiceInputMessages.START_FAILED, VoiceErrorAction.RETRY)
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
        capturedDraft = null
        activeOwnerKey = null
        _state.update { VoiceInputState() }
        publishState()
        if (pendingOperations == 0) releaseSession()
    }

    private fun enterError(message: Wave11FText, action: VoiceErrorAction?) {
        capturedDraft = null
        _state.update { it.copy(phase = VoicePhase.ERROR, error = message, errorAction = action) }
        publishState()
        if (pendingOperations == 0) releaseSession()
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
                    releaseSession()
                }
            }
        }
    }

    private fun armPendingSend(op: Int, action: () -> Unit) {
        pendingSendOp = op
        pendingSendAction = action
    }

    private fun consumePendingSend(op: Int): (() -> Unit)? {
        val action = if (pendingSendOp == op) pendingSendAction else null
        clearPendingSend()
        return action
    }

    private fun clearPendingSend() {
        pendingSendOp = -1
        pendingSendAction = null
    }

    private fun isAnotherSessionActive(): Boolean = registry.isAnotherSessionActive(this)

    private fun acquireSession(initialState: VoiceInputState, ownerKey: String?): Boolean =
        registry.acquire(
            handle = this,
            state = initialState,
            ownerKey = ownerKey,
            label = label,
            isAvailable = transcriber != null,
        )

    private fun publishState() {
        registry.publish(
            handle = this,
            state = _state.value,
            ownerKey = activeOwnerKey,
            label = label,
            isAvailable = transcriber != null,
        )
    }

    private fun releaseSession() {
        registry.releaseActive(this)
    }

    private companion object {
        val applicationScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
}
