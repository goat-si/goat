package si.goat.mobile.features.voiceinput

import androidx.lifecycle.ViewModel
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * Dictation controller. Production Android has no transcriber
 * (apps/mobile/src/native/voiceTranscription.ts returns null), so start lands on NOT_AVAILABLE.
 * One process-wide session is held from a successful acquire until this VM enters IDLE or ERROR.
 */
class VoiceInputViewModel(
    private val transcriber: VoiceTranscriber?,
    private val draft: VoiceDraftBinding,
    private val locale: String = "auto",
    private val location: VoiceLocation = VoiceLocation.ThisDevice,
    private val teardownScope: CoroutineScope = applicationScope,
) : ViewModel() {
    private val _state = MutableStateFlow(VoiceInputState())
    val state: StateFlow<VoiceInputState> = _state.asStateFlow()

    private var pendingOperations = 0

    @Volatile
    private var operationToken: Int = 0

    @Volatile
    private var capturedDraft: VoiceDraftSnapshot? = null

    fun start() {
        val phase = _state.value.phase
        if (phase != VoicePhase.IDLE && phase != VoicePhase.ERROR) return
        val initiating = draft.capture()
        if (initiating == null) {
            enterError(VoiceInputMessages.DRAFT_UNAVAILABLE, VoiceErrorAction.RETRY)
            return
        }
        val op = ++operationToken
        _state.update {
            it.copy(
                phase = VoicePhase.PREPARING,
                error = null,
                errorAction = null,
                location = location,
                elapsedSeconds = 0.0,
                level = 0.0,
            )
        }
        if (!acquireSession()) {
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

    fun stopAndCommit() {
        if (_state.value.phase != VoicePhase.RECORDING) return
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
        if (active == null) {
            if (isCurrent(op)) enterError(VoiceInputMessages.FINISH_FAILED, VoiceErrorAction.RETRY)
            return
        }
        launchOperation {
            var uri: String? = null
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
                    enterError(VoiceInputMessages.FINISH_FAILED, VoiceErrorAction.RETRY)
                    return@launchOperation
                }
                val transcript = try {
                    active.transcribe(uri, locale)
                } catch (error: CancellationException) {
                    throw error
                } catch (error: Exception) {
                    if (isCurrent(op)) enterError(transcriptionMessage(error), VoiceErrorAction.RETRY)
                    return@launchOperation
                }
                if (!isCurrent(op)) return@launchOperation
                when (val commit = resolveVoiceTranscriptCommit(captured, draft.capture(), transcript, locale)) {
                    is VoiceTranscriptCommit.Committed -> {
                        draft.commit(commit.text, commit.caret)
                        if (isCurrent(op)) enterIdle()
                    }
                    VoiceTranscriptCommit.Stale ->
                        enterError(VoiceInputMessages.STALE, VoiceErrorAction.RETRY)
                    VoiceTranscriptCommit.Empty ->
                        enterError(VoiceInputMessages.NO_SPEECH, VoiceErrorAction.RETRY)
                }
            } catch (error: CancellationException) {
                throw error
            } catch (_: Throwable) {
                if (isCurrent(op)) enterError(VoiceInputMessages.FINISH_FAILED, VoiceErrorAction.RETRY)
            } finally {
                try {
                    recoverStuckFinish(op)
                } finally {
                    releaseRecording(active, uri)
                }
            }
        }
    }

    fun cancel() {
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

    fun onAppBackground() {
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
    }

    fun onMeter(db: Double?) {
        _state.update { it.copy(level = voiceMeterLevel(db)) }
    }

    override fun onCleared() {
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

    private fun preparationMessage(error: Throwable): String {
        val coded = error as? VoiceTranscriptionException
        if (coded?.code == "voice-operation-busy" || error.message == "voice-operation-busy") {
            return VoiceInputMessages.BUSY
        }
        if (coded?.code == "unsupported-locale") return VoiceInputMessages.UNSUPPORTED_LOCALE
        return VoiceInputMessages.PREPARE_FAILED
    }

    private fun transcriptionMessage(error: Throwable): String {
        val coded = error as? VoiceTranscriptionException
        if (coded?.code == "voice-operation-busy" || error.message == "voice-operation-busy") {
            return VoiceInputMessages.BUSY
        }
        return VoiceInputMessages.TRANSCRIBE_FAILED
    }

    private fun enterIdle() {
        if (pendingOperations == 0) releaseSession()
        capturedDraft = null
        _state.update { VoiceInputState() }
    }

    private fun enterError(message: String, action: VoiceErrorAction?) {
        if (pendingOperations == 0) releaseSession()
        capturedDraft = null
        _state.update { it.copy(phase = VoicePhase.ERROR, error = message, errorAction = action) }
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

    private fun acquireSession(): Boolean = owner.compareAndSet(null, this)

    private fun releaseSession() {
        owner.compareAndSet(this, null)
    }

    private companion object {
        val owner = AtomicReference<Any?>(null)
        val applicationScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
}
