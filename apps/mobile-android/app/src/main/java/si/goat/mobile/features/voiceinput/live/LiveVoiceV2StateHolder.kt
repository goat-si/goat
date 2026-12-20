package si.goat.mobile.features.voiceinput.live

import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * Full-duplex Live Voice v2 session lifecycle state machine.
 */
enum class LiveVoiceV2SessionState {
    IDLE,
    CONNECTING,
    LISTENING,
    THINKING,
    SPEAKING,
    RECONNECTING,
    ERROR,
}

data class LiveVoiceV2CaptionItem(
    val turnId: String,
    val segmentId: String,
    val utteranceId: String,
    val role: LiveV2Role,
    val text: String,
    val isFinal: Boolean,
    val interrupted: Boolean,
    val rev: Long,
    val firstSeq: Long,
)

data class LiveVoiceV2UiSnapshot(
    val sessionState: LiveVoiceV2SessionState = LiveVoiceV2SessionState.IDLE,
    val sessionId: String? = null,
    val targetRef: String? = null,
    val isMuted: Boolean = false,
    val inputLevel: Float = 0f,
    val captions: List<LiveVoiceV2CaptionItem> = emptyList(),
    val activeOutputGeneration: String? = null,
    val reconnectAttempt: Int = 0,
    val capabilities: LiveV2Capabilities? = null,
    val byok: LiveVoiceByokUiState = LiveVoiceByokUiState(),
    val error: LiveVoiceV2Error? = null,
) {
    val canBargeIn: Boolean
        get() = sessionState == LiveVoiceV2SessionState.SPEAKING

    val isActive: Boolean
        get() = sessionState != LiveVoiceV2SessionState.IDLE &&
            sessionState != LiveVoiceV2SessionState.ERROR
}

/**
 * Platform audio capture/playback seam for full-duplex Live Voice v2.
 * All capture & playback resources MUST be released on [releaseAll].
 */
interface LiveVoiceAudioBridge {
    fun startCapture(sampleRateHz: Int, onPcmChunk: (ByteArray, Float) -> Unit): Boolean
    fun setCaptureMuted(muted: Boolean)
    fun stopCapture()
    fun configurePlayback(sampleRateHz: Int) = Unit
    fun playAudioChunk(pcm16Bytes: ByteArray)
    fun cutPlayback()
    fun releaseAll()
}

private data class StartParams(
    val targetRef: String,
    val offer: LiveV2Offer,
    val model: String?,
    val voice: String?,
    val locale: String?,
)

/**
 * State holder managing the full-duplex Live Voice v2 session FSM, monotonic caption/snapshot
 * reduction, barge-in cancellation, transient reconnect with bounded backoff, and automatic
 * audio teardown on Android background / lifecycle `ON_STOP`.
 */
class LiveVoiceV2StateHolder(
    private val wireClient: LiveVoiceV2WireClient,
    private val byokStore: LiveVoiceV2ByokStore,
    private val audioBridge: LiveVoiceAudioBridge,
    private val scope: CoroutineScope,
    private val maxReconnectAttempts: Int = 3,
    private val baseReconnectDelayMs: Long = 500L,
    private val clockMs: () -> Long = System::currentTimeMillis,
) : DefaultLifecycleObserver {

    private val stateLock = Any()
    private val _state = MutableStateFlow(LiveVoiceV2UiSnapshot(byok = byokStore.state.value))
    val state: StateFlow<LiveVoiceV2UiSnapshot> = _state.asStateFlow()

    private val byokObserverJob: Job = scope.launch {
        byokStore.state.collect { byokUi ->
            _state.update { it.copy(byok = byokUi) }
        }
    }

    @Volatile
    private var sessionJob: Job? = null

    @Volatile
    private var activeSocket: LiveVoiceWebSocketConnection? = null

    @Volatile
    private var activeBinding: LiveV2Binding? = null

    private var lastStartParams: StartParams? = null
    private var lastSeq: Long = 0L
    private var needsResync: Boolean = false
    private var resyncRequestedAtSeq: Long = -1L

    @Volatile
    private var cutGeneration: String? = null

    @Volatile
    private var isPlaybackCut: Boolean = false

    private var lastUpdatedAtMs: Long = 0L
    private val captionOrder = linkedMapOf<Pair<String, String>, LiveVoiceV2CaptionItem>()

    fun start(
        targetRef: String,
        offer: LiveV2Offer,
        model: String? = null,
        voice: String? = null,
        locale: String? = null,
    ) {
        val params = StartParams(targetRef, offer, model, voice, locale)
        synchronized(stateLock) {
            val current = _state.value.sessionState
            if (current != LiveVoiceV2SessionState.IDLE && current != LiveVoiceV2SessionState.ERROR) {
                return
            }
            sessionJob?.cancel()
            sessionJob = null
            lastStartParams = params
            resetEpochStateLocked(clearCaptions = true)
            launchConnectLocked(params, reconnectAttempt = 0, retryAfterMs = null)
        }
    }

    fun retry() {
        synchronized(stateLock) {
            if (_state.value.sessionState != LiveVoiceV2SessionState.ERROR) return
            val params = lastStartParams ?: return
            sessionJob?.cancel()
            sessionJob = null
            resetEpochStateLocked(clearCaptions = false)
            launchConnectLocked(params, reconnectAttempt = 0, retryAfterMs = null)
        }
    }

    fun toggleMute() {
        setMuted(!_state.value.isMuted)
    }

    fun setMuted(muted: Boolean) {
        audioBridge.setCaptureMuted(muted)
        _state.update {
            it.copy(
                isMuted = muted,
                inputLevel = if (muted) 0f else it.inputLevel,
            )
        }
    }

    fun bargeIn() {
        val sendArgs = synchronized(stateLock) {
            val snapshot = _state.value
            if (snapshot.sessionState != LiveVoiceV2SessionState.SPEAKING && snapshot.activeOutputGeneration == null) {
                return
            }
            val generation = snapshot.activeOutputGeneration
            val socket = activeSocket
            val binding = activeBinding
            cutGeneration = generation
            isPlaybackCut = true
            audioBridge.cutPlayback()
            _state.update {
                it.copy(
                    sessionState = LiveVoiceV2SessionState.LISTENING,
                    activeOutputGeneration = null,
                )
            }
            Triple(socket, binding, generation)
        }
        val (socket, binding, generation) = sendArgs
        if (socket != null && binding != null && generation != null) {
            scope.launch {
                wireClient.sendControl(socket, binding, LiveV2ClientControl.Interrupt(generation))
            }
        }
    }

    fun stop() {
        teardownSession(targetState = LiveVoiceV2SessionState.IDLE, error = null, notifyHostStop = true)
    }

    /**
     * Unconditionally tears down microphone capture, audio playback, and active sockets when
     * the app enters the background.
     */
    fun onBackgrounded() {
        val shouldTeardown = synchronized(stateLock) { _state.value.isActive || activeSocket != null }
        if (shouldTeardown) {
            teardownSession(targetState = LiveVoiceV2SessionState.IDLE, error = null, notifyHostStop = true)
        } else {
            audioBridge.releaseAll()
        }
    }

    override fun onStop(owner: LifecycleOwner) {
        onBackgrounded()
    }

    fun dispose() {
        teardownSession(targetState = LiveVoiceV2SessionState.IDLE, error = null, notifyHostStop = true)
        byokObserverJob.cancel()
    }

    private fun launchConnectLocked(
        params: StartParams,
        reconnectAttempt: Int,
        retryAfterMs: Long?,
    ) {
        sessionJob?.cancel()
        _state.update {
            it.copy(
                sessionState = if (reconnectAttempt == 0) {
                    LiveVoiceV2SessionState.CONNECTING
                } else {
                    LiveVoiceV2SessionState.RECONNECTING
                },
                targetRef = params.targetRef,
                reconnectAttempt = reconnectAttempt,
                error = null,
            )
        }
        sessionJob = scope.launch {
            try {
                if (reconnectAttempt > 0) {
                    val shift = (reconnectAttempt - 1).coerceIn(0, 5)
                    val backoffMs = baseReconnectDelayMs * (1L shl shift)
                    val waitMs = maxOf(backoffMs, retryAfterMs ?: 0L)
                    delay(waitMs)
                }
                connectAndRun(params, reconnectAttempt)
            } catch (c: CancellationException) {
                throw c
            } catch (_: Throwable) {
                failSession(LiveVoiceV2Error(LiveV2ErrorCode.START_FAILED, recoverable = false))
            }
        }
    }

    private suspend fun connectAndRun(params: StartParams, reconnectAttempt: Int) {
        val capabilities = _state.value.capabilities ?: wireClient.fetchCapabilities().getOrElse { err ->
            handleConnectionFailure(params, reconnectAttempt, toVoiceError(err))
            return
        }
        if (!capabilities.isUsable) {
            val code = capabilities.unavailableReason ?: LiveV2ErrorCode.TRANSPORT_UNAVAILABLE
            failSession(LiveVoiceV2Error(code, recoverable = false))
            return
        }
        _state.update { it.copy(capabilities = capabilities) }

        val started = wireClient.startSession(
            LiveV2StartRequest(
                targetRef = params.targetRef,
                media = params.offer,
                model = params.model,
                voice = params.voice,
                locale = params.locale,
            ),
        ).getOrElse { err ->
            handleConnectionFailure(params, reconnectAttempt, toVoiceError(err))
            return
        }

        // Uplink capture rate comes from the offer (Gemini PCM requires 16 kHz uplink while
        // returning 24 kHz downlink playback in started.media). WebRTC transports carry audio over
        // RTC, never over the v2 WebSocket binary channel.
        val captureSampleRateHz: Int? = when (val offer = params.offer) {
            is LiveV2Offer.GeminiPcm -> GEMINI_UPLINK_SAMPLE_RATE_HZ
            is LiveV2Offer.LocalStt -> offer.sampleRateHz
            is LiveV2Offer.CodexWebrtc, is LiveV2Offer.OpenaiWebrtc -> null
        }
        val playbackSampleRateHz: Int? = when (val media = started.media) {
            is LiveV2Media.GeminiPcm -> media.sampleRateHz
            is LiveV2Media.LocalStt -> media.sampleRateHz
            is LiveV2Media.CodexWebrtc, is LiveV2Media.OpenaiWebrtc -> null
        }

        val socket = wireClient.openSessionSocket(started.sessionId).getOrElse { err ->
            handleConnectionFailure(params, reconnectAttempt, toVoiceError(err))
            return
        }

        var claimedByActiveState = false
        var pcmChannel: Channel<ByteArray>? = null
        var pcmSenderJob: Job? = null
        try {
            val binding = started.toBinding()
            synchronized(stateLock) {
                activeSocket = socket
                activeBinding = binding
                lastSeq = 0L
                needsResync = false
                resyncRequestedAtSeq = -1L
                cutGeneration = null
                isPlaybackCut = false
                lastUpdatedAtMs = clockMs()
                claimedByActiveState = true
            }

            if (playbackSampleRateHz != null) {
                audioBridge.configurePlayback(playbackSampleRateHz)
            }

            if (captureSampleRateHz != null) {
                val channel = Channel<ByteArray>(
                    capacity = PCM_UPLINK_CHANNEL_CAPACITY,
                    onBufferOverflow = BufferOverflow.DROP_OLDEST,
                )
                pcmChannel = channel
                pcmSenderJob = scope.launch {
                    for (chunk in channel) {
                        if (activeSocket !== socket) break
                        wireClient.sendAudioChunk(socket, chunk)
                    }
                }
                val captureOk = audioBridge.startCapture(captureSampleRateHz) { pcmChunk, level ->
                    if (!_state.value.isMuted && activeSocket === socket) {
                        _state.update { it.copy(inputLevel = level.coerceIn(0f, 1f)) }
                        channel.trySend(pcmChunk)
                    }
                }
                if (!captureOk) {
                    failSession(LiveVoiceV2Error(LiveV2ErrorCode.MIC_BUSY, recoverable = false))
                    return
                }
                audioBridge.setCaptureMuted(_state.value.isMuted)
            }

            _state.update {
                it.copy(
                    sessionState = LiveVoiceV2SessionState.LISTENING,
                    sessionId = started.sessionId,
                    reconnectAttempt = 0,
                    error = null,
                )
            }

            var terminalHandled = false
            socket.incomingFrames.collect { frame ->
                if (activeSocket !== socket) return@collect
                when (frame) {
                    is LiveVoiceWsFrame.BinaryAudio -> {
                        val shouldPlay = synchronized(stateLock) {
                            val activeGen = _state.value.activeOutputGeneration
                            !isPlaybackCut && activeGen != null && activeGen != cutGeneration
                        }
                        if (shouldPlay) {
                            audioBridge.playAudioChunk(frame.pcm16Bytes)
                        }
                    }
                    is LiveVoiceWsFrame.Text -> {
                        val currentBinding = synchronized(stateLock) { activeBinding } ?: return@collect
                        val decoded = LiveVoiceV2Codec.decodeServerFrame(frame.payload, currentBinding) ?: return@collect
                        terminalHandled = handleServerFrame(socket, decoded, params, reconnectAttempt)
                        if (terminalHandled) {
                            return@collect
                        }
                    }
                    is LiveVoiceWsFrame.Closed -> {
                        terminalHandled = true
                        val isNormal = frame.code == 1000 && frame.reason == "client_stop"
                        if (isNormal) {
                            teardownSession(LiveVoiceV2SessionState.IDLE, error = null, notifyHostStop = false)
                        } else {
                            handleTransientDrop(
                                params = params,
                                currentAttempt = reconnectAttempt,
                                error = LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = true),
                            )
                        }
                    }
                }
            }

            // If incomingFrames completed normally without emitting Closed while still active,
            // treat as a transient disconnect so mic capture and UI state never wedge.
            if (!terminalHandled && activeSocket === socket) {
                handleTransientDrop(
                    params = params,
                    currentAttempt = reconnectAttempt,
                    error = LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = true),
                )
            }
        } finally {
            pcmChannel?.close()
            pcmSenderJob?.cancel()
            if (!claimedByActiveState) {
                withContext(NonCancellable) {
                    socket.close(1000, "cancelled_before_attach")
                }
            }
        }
    }

    private suspend fun handleServerFrame(
        socket: LiveVoiceWebSocketConnection,
        frame: LiveV2ServerFrame,
        params: StartParams,
        reconnectAttempt: Int,
    ): Boolean {
        val currentBinding = synchronized(stateLock) {
            val existing = activeBinding ?: return false
            if (frame.scopeRevision < existing.scopeRevision) {
                return false
            }
            val updated = if (frame.scopeRevision > existing.scopeRevision) {
                existing.copy(scopeRevision = frame.scopeRevision).also { activeBinding = it }
            } else {
                existing
            }
            lastUpdatedAtMs = clockMs()
            updated
        }

        // Terminal frames end the session immediately regardless of sequence gap.
        when (val payload = frame.payload) {
            is LiveV2ServerPayload.Closed -> {
                if (payload.code == LiveV2ErrorCode.USER_END) {
                    teardownSession(LiveVoiceV2SessionState.IDLE, error = null, notifyHostStop = false)
                } else if (payload.recoverable || payload.code == LiveV2ErrorCode.DISCONNECTED) {
                    handleTransientDrop(
                        params,
                        reconnectAttempt,
                        LiveVoiceV2Error(payload.code, recoverable = true, retryAfterMs = payload.retryAfterMs),
                    )
                } else {
                    failSession(LiveVoiceV2Error(payload.code, recoverable = false, retryAfterMs = payload.retryAfterMs))
                }
                return true
            }
            is LiveV2ServerPayload.Error -> {
                if (!payload.recoverable) {
                    failSession(LiveVoiceV2Error(payload.code, recoverable = false, retryAfterMs = payload.retryAfterMs))
                    return true
                }
                // Recoverable Error frames keep the session alive (liveV2.ts:520); fall through to seq check.
            }
            is LiveV2ServerPayload.Snapshot -> {
                synchronized(stateLock) {
                    applySnapshotLocked(payload.snapshot)
                }
                return false
            }
            else -> Unit
        }

        // Sequence monotonicity & single-resync-per-gap invariant (liveV2.ts:520-529).
        val resyncSeqToRequest: Long? = synchronized(stateLock) {
            if (frame.seq <= lastSeq) return false
            if (frame.seq > lastSeq + 1L) {
                needsResync = true
                if (resyncRequestedAtSeq != lastSeq) {
                    resyncRequestedAtSeq = lastSeq
                    lastSeq
                } else {
                    null
                }
            } else if (needsResync) {
                return false
            } else {
                lastSeq = frame.seq
                when (val payload = frame.payload) {
                    is LiveV2ServerPayload.Caption -> applyCaptionLocked(payload.caption, frame.seq)
                    is LiveV2ServerPayload.Phase -> applyPhaseLocked(payload.phase)
                    is LiveV2ServerPayload.Error,
                    is LiveV2ServerPayload.Work,
                    is LiveV2ServerPayload.Snapshot,
                    is LiveV2ServerPayload.Closed -> Unit
                }
                return false
            }
        }

        if (resyncSeqToRequest != null) {
            wireClient.sendControl(socket, currentBinding, LiveV2ClientControl.Resync(afterSeq = resyncSeqToRequest))
        }
        return false
    }

    private fun applyCaptionLocked(caption: LiveV2Caption, seq: Long) {
        val key = caption.turnId to caption.segmentId
        val existing = captionOrder[key]
        if (existing != null && caption.rev < existing.rev) return

        when (caption.op) {
            LiveV2CaptionOp.DISCARD -> {
                captionOrder.remove(key)
            }
            LiveV2CaptionOp.APPEND -> {
                val addition = caption.text.orEmpty()
                val nextText = if (existing == null) addition else existing.text + addition
                captionOrder[key] = LiveVoiceV2CaptionItem(
                    turnId = caption.turnId,
                    segmentId = caption.segmentId,
                    utteranceId = caption.utteranceId,
                    role = caption.role,
                    text = nextText,
                    isFinal = false,
                    interrupted = false,
                    rev = caption.rev,
                    firstSeq = existing?.firstSeq ?: seq,
                )
            }
            LiveV2CaptionOp.REPLACE -> {
                captionOrder[key] = LiveVoiceV2CaptionItem(
                    turnId = caption.turnId,
                    segmentId = caption.segmentId,
                    utteranceId = caption.utteranceId,
                    role = caption.role,
                    text = caption.text.orEmpty(),
                    isFinal = false,
                    interrupted = false,
                    rev = caption.rev,
                    firstSeq = existing?.firstSeq ?: seq,
                )
            }
            LiveV2CaptionOp.FINAL -> {
                val finalText = caption.text ?: existing?.text.orEmpty()
                captionOrder[key] = LiveVoiceV2CaptionItem(
                    turnId = caption.turnId,
                    segmentId = caption.segmentId,
                    utteranceId = caption.utteranceId,
                    role = caption.role,
                    text = finalText,
                    isFinal = true,
                    interrupted = existing?.interrupted ?: false,
                    rev = caption.rev,
                    firstSeq = existing?.firstSeq ?: seq,
                )
            }
            LiveV2CaptionOp.INTERRUPT -> {
                val cutText = caption.text ?: truncateCodePoints(existing?.text.orEmpty(), caption.heardChars)
                captionOrder[key] = LiveVoiceV2CaptionItem(
                    turnId = caption.turnId,
                    segmentId = caption.segmentId,
                    utteranceId = caption.utteranceId,
                    role = caption.role,
                    text = cutText,
                    isFinal = true,
                    interrupted = true,
                    rev = caption.rev,
                    firstSeq = existing?.firstSeq ?: seq,
                )
                cutGeneration = caption.outputGeneration ?: cutGeneration
                isPlaybackCut = true
                audioBridge.cutPlayback()
            }
        }
        trimCaptionHistoryLocked()
        _state.update { it.copy(captions = captionOrder.values.toList()) }
    }

    private fun applyPhaseLocked(phase: LiveV2Phase) {
        if (phase.output == LiveV2OutputPhase.PLAYING) {
            val gen = phase.outputGeneration
            // Suppress stale PLAYING frames still referencing a generation we already cut.
            if (isPlaybackCut && (gen == null || gen == cutGeneration)) {
                return
            }
            if (gen != null && gen != cutGeneration) {
                isPlaybackCut = false
                cutGeneration = null
            }
        }
        if (phase.output == LiveV2OutputPhase.CUT) {
            audioBridge.cutPlayback()
            cutGeneration = phase.outputGeneration ?: cutGeneration
            isPlaybackCut = true
        }
        val nextState = when {
            phase.input == LiveV2InputPhase.SPEECH -> LiveVoiceV2SessionState.LISTENING
            phase.output == LiveV2OutputPhase.PLAYING -> LiveVoiceV2SessionState.SPEAKING
            phase.output == LiveV2OutputPhase.THINKING -> LiveVoiceV2SessionState.THINKING
            else -> LiveVoiceV2SessionState.LISTENING
        }
        val nextGen = if (phase.output == LiveV2OutputPhase.PLAYING) {
            phase.outputGeneration
        } else {
            null
        }
        _state.update {
            it.copy(
                sessionState = nextState,
                activeOutputGeneration = nextGen,
            )
        }
    }

    private fun applySnapshotLocked(snapshot: LiveV2Snapshot) {
        // Strictly reject stale snapshots that would rewind lastSeq; ignore redundant equal-seq
        // snapshots when not recovering from a gap or initial epoch start.
        if (snapshot.throughSeq < lastSeq) return
        val recovering = needsResync || lastSeq == 0L
        if (snapshot.throughSeq == lastSeq && !recovering) return

        captionOrder.clear()
        val combined = (snapshot.recentFinals + snapshot.activeSegments).sortedBy { it.firstSeq }
        for (segment in combined) {
            val c = segment.caption
            val key = c.turnId to c.segmentId
            captionOrder[key] = LiveVoiceV2CaptionItem(
                turnId = c.turnId,
                segmentId = c.segmentId,
                utteranceId = c.utteranceId,
                role = c.role,
                text = c.text.orEmpty(),
                isFinal = c.op == LiveV2CaptionOp.FINAL || c.op == LiveV2CaptionOp.INTERRUPT,
                interrupted = c.op == LiveV2CaptionOp.INTERRUPT,
                rev = c.rev,
                firstSeq = segment.firstSeq,
            )
        }
        lastSeq = snapshot.throughSeq
        needsResync = false
        resyncRequestedAtSeq = -1L

        val lastGen = snapshot.generations.lastOrNull()
        val candidateGen = lastGen?.takeIf { !it.cut }?.outputGeneration
        val playingGen = if (isPlaybackCut && candidateGen == cutGeneration) {
            null
        } else {
            if (candidateGen != null && candidateGen != cutGeneration) {
                isPlaybackCut = false
                cutGeneration = null
            }
            candidateGen
        }
        _state.update {
            it.copy(
                captions = captionOrder.values.toList(),
                activeOutputGeneration = playingGen,
                sessionState = if (playingGen != null) {
                    LiveVoiceV2SessionState.SPEAKING
                } else {
                    LiveVoiceV2SessionState.LISTENING
                },
            )
        }
    }

    private fun handleConnectionFailure(
        params: StartParams,
        reconnectAttempt: Int,
        error: LiveVoiceV2Error,
    ) {
        if (error.recoverable && reconnectAttempt < maxReconnectAttempts) {
            handleTransientDrop(params, reconnectAttempt, error)
        } else {
            failSession(error)
        }
    }

    private fun handleTransientDrop(
        params: StartParams,
        currentAttempt: Int,
        error: LiveVoiceV2Error,
    ) {
        val oldSocket = synchronized(stateLock) {
            audioBridge.stopCapture()
            audioBridge.cutPlayback()
            val sock = activeSocket
            activeSocket = null
            activeBinding = null
            sock
        }
        if (oldSocket != null) {
            scope.launch { oldSocket.close(1001, "reconnecting") }
        }
        val nextAttempt = currentAttempt + 1
        if (nextAttempt <= maxReconnectAttempts) {
            synchronized(stateLock) {
                launchConnectLocked(params, reconnectAttempt = nextAttempt, retryAfterMs = error.retryAfterMs)
            }
        } else {
            failSession(error)
        }
    }

    private fun failSession(error: LiveVoiceV2Error) {
        teardownSession(targetState = LiveVoiceV2SessionState.ERROR, error = error, notifyHostStop = false)
    }

    private fun teardownSession(
        targetState: LiveVoiceV2SessionState,
        error: LiveVoiceV2Error?,
        notifyHostStop: Boolean,
    ) {
        val cleanup = synchronized(stateLock) {
            val jobToCancel = sessionJob
            sessionJob = null
            jobToCancel?.cancel()

            val socket = activeSocket
            val binding = activeBinding
            activeSocket = null
            activeBinding = null
            cutGeneration = null
            isPlaybackCut = false

            audioBridge.releaseAll()

            _state.update {
                it.copy(
                    sessionState = targetState,
                    sessionId = null,
                    inputLevel = 0f,
                    activeOutputGeneration = null,
                    reconnectAttempt = 0,
                    error = error,
                )
            }
            socket to binding
        }

        val (socket, binding) = cleanup
        if (socket != null) {
            scope.launch {
                if (notifyHostStop && binding != null) {
                    wireClient.sendControl(socket, binding, LiveV2ClientControl.Stop)
                }
                socket.close(1000, "client_stop")
            }
        }
    }

    private fun resetEpochStateLocked(clearCaptions: Boolean) {
        lastSeq = 0L
        needsResync = false
        resyncRequestedAtSeq = -1L
        cutGeneration = null
        isPlaybackCut = false
        if (clearCaptions) {
            captionOrder.clear()
            _state.update { it.copy(captions = emptyList()) }
        }
    }

    private fun trimCaptionHistoryLocked() {
        while (captionOrder.size > MAX_RETAINED_CAPTIONS) {
            val oldestKey = captionOrder.keys.firstOrNull() ?: break
            captionOrder.remove(oldestKey)
        }
    }

    private fun truncateCodePoints(text: String, heardChars: Long?): String {
        if (heardChars == null || text.isEmpty()) return text
        val limit = heardChars.coerceAtMost(Int.MAX_VALUE.toLong()).toInt()
        if (limit <= 0) return ""
        val total = text.codePointCount(0, text.length)
        if (limit >= total) return text
        val endIndex = text.offsetByCodePoints(0, limit)
        return text.substring(0, endIndex)
    }

    private fun toVoiceError(err: Throwable): LiveVoiceV2Error =
        err as? LiveVoiceV2Error ?: LiveVoiceV2Error(LiveV2ErrorCode.START_FAILED, recoverable = false)

    companion object {
        private const val MAX_RETAINED_CAPTIONS = 100
        private const val PCM_UPLINK_CHANNEL_CAPACITY = 32
        private const val GEMINI_UPLINK_SAMPLE_RATE_HZ = 16_000
    }
}
