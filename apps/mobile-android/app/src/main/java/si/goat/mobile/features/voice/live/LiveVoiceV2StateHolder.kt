package si.goat.mobile.features.voice.live

import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * One live call: its session with the computer, its captions and cards, its microphone and its sound, and its reconnects.
 * The sound travels over the session's socket, or over WebRTC when the computer offers that.
 *
 * In the background the call is muted and stays. If its line drops there, it comes back with the app
 * (RN `liveConversation.ts`).
 */
class LiveVoiceV2StateHolder internal constructor(
    private val wireClient: LiveVoiceV2WireClient,
    private val byokStore: LiveVoiceV2ByokStore,
    private val audioBridge: LiveVoiceAudioBridge,
    private val scope: CoroutineScope,
    private val maxReconnectAttempts: Int = 3,
    private val baseReconnectDelayMs: Long = 500L,
    private val clockMs: () -> Long = System::currentTimeMillis,
    voiceSession: RustWave2LiveVoiceAdapter = RustWave2LiveVoiceAdapter.create(),
    /** Null on a phone that can make no WebRTC call. */
    private val webRtc: LiveVoiceWebRtcPeerFactory? = null,
    /** Null when what was said has no conversation to go to. */
    private val conversation: LiveVoiceConversation? = null,
    private val speaker: () -> LiveVoiceSpeaker = { SilentLiveVoiceSpeaker },
) : DefaultLifecycleObserver, LiveVoiceCallActions {

    private val mirror = LiveVoiceCoreMirror(voiceSession)
    private val stateLock = Any()
    private val _state = MutableStateFlow(LiveVoiceV2UiSnapshot(byok = byokStore.state.value, actions = this))
    val state: StateFlow<LiveVoiceV2UiSnapshot> = _state.asStateFlow()

    init {
        audioBridge.setRouteListener(object : LiveVoiceAudioRouteListener {
            override fun onRouteChanged(route: LiveVoiceAudioRoute) = _state.update { it.copy(audioRoute = route) }

            override fun onHeadsetLost(playsAloud: Boolean) {
                setMuted(true)
                if (playsAloud && !_state.value.isSpeakerMuted) toggleSpeaker()
                _state.update { it.copy(headsetLost = true) }
            }

            override fun onAudioTaken() {
                if (_state.value.isActive) changeMute { it.copy(isMuted = true) }
            }

            override fun onAudioPaused(paused: Boolean) {
                isAudioPaused = paused
                if (!paused && isTaken()) return changeMute(::giveBack)
                // Only the page changes. Telling the engine to unmute would take the audio back from the other app at once.
                synchronized(stateLock) { syncRtcSoundLocked() }
            }
        })
    }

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

    private var lastStartParams: LiveVoiceStartParams? = null
    private val record = LiveVoiceSessionRecord(onCut = audioBridge::cutPlayback)

    /** The WebRTC connection of the session, when its sound does not travel over the socket. */
    private var rtc: LiveVoiceWebRtcCall? = null

    /** The provider's own channel of an OpenAI call. */
    private var provider: LiveVoiceByokChannel? = null
    private var replies: LiveVoiceProviderReplies? = null

    /** This phone's WebView has no WebRTC, so the call looks at the other transports. */
    private var lacksWebRtc = webRtc == null

    /** Turns of the conversation, for a session that only writes down what was said. They outlive a dropped line. */
    private var localTurns: LiveVoiceLocalTurns? = null
    private var localState: LiveVoiceV2SessionState? = null

    @Volatile
    private var isInBackground = false

    @Volatile
    private var isAudioPaused = false

    /** The line dropped in the background. The call comes back with the app. */
    private var returnsWithApp: LiveVoiceStartParams? = null
    private var currentAttempt = 0
    private var attemptLimit = maxReconnectAttempts

    /** Null until sound flows, and again as soon as the line drops. */
    private var connectedAtMs: Long? = null

    fun start(
        targetRef: String,
        /** The person's own choice. Null picks the best one the computer offers. */
        preferred: LiveV2Transport? = null,
        model: String? = null,
        voice: String? = null,
        locale: String? = null,
    ) {
        val params = LiveVoiceStartParams(targetRef, preferred, model, voice, locale)
        synchronized(stateLock) {
            val current = _state.value.sessionState
            if (current != LiveVoiceV2SessionState.IDLE && current != LiveVoiceV2SessionState.ERROR) {
                return
            }
            sessionJob?.cancel()
            sessionJob = null
            lastStartParams = params
            record.reset()
            record.captions.clear()
            record.workCards.clear()
            _state.update { it.copy(isSpeakerMuted = false) }
            publishLocked()
            launchConnectLocked(params, reconnectAttempt = 0, retryAfterMs = null)
        }
    }

    fun retry(preferred: LiveV2Transport? = lastStartParams?.preferred) {
        synchronized(stateLock) {
            if (_state.value.sessionState != LiveVoiceV2SessionState.ERROR) return
            val params = lastStartParams?.copy(preferred = preferred) ?: return
            lastStartParams = params
            // The computer may offer more now, for example after a key was added on the error card.
            _state.update { it.copy(capabilities = null) }
            sessionJob?.cancel()
            sessionJob = null
            record.reset()
            launchConnectLocked(params, reconnectAttempt = 0, retryAfterMs = null)
        }
    }

    fun toggleMute() {
        setMuted(!_state.value.isMuted)
    }

    fun setMuted(muted: Boolean) = changeMute { it.copy(isMuted = muted, isMutedByPerson = muted, headsetLost = false) }

    /** The call is muted, but not by the person. */
    private fun isTaken(): Boolean = _state.value.run { isMuted && !isMutedByPerson }

    /** Opens what the person did not close. They, or a lost headset, may have closed it a moment ago. */
    private fun giveBack(now: LiveVoiceV2UiSnapshot) = now.copy(isMuted = now.isMutedByPerson)

    private fun changeMute(change: (LiveVoiceV2UiSnapshot) -> LiveVoiceV2UiSnapshot) {
        _state.update { change(it).run { if (isMuted) copy(inputLevel = 0f) else this } }
        mirror.muted(_state.value.isMuted)
        applySound()
    }

    /** Nothing the person says may leave the phone now. */
    private fun isMicrophoneResting(): Boolean = _state.value.isMuted || isInBackground || localState != null

    private fun applySound() {
        synchronized(stateLock) { syncRtcSoundLocked() }
        // Last, because a refused unmute mutes the call again from another thread.
        audioBridge.setCaptureMuted(isMicrophoneResting())
    }

    private fun syncRtcSoundLocked() {
        rtc?.setSound(
            muted = isMicrophoneResting() || isAudioPaused,
            speaker = !_state.value.isSpeakerMuted && !isAudioPaused,
            cut = record.isCut,
        )
    }

    override fun toggleSpeaker() {
        synchronized(stateLock) {
            val silent = !_state.value.isSpeakerMuted
            _state.update { it.copy(isSpeakerMuted = silent) }
            if (silent) {
                audioBridge.cutPlayback()
                localTurns?.stopSpeaking()
            }
            syncRtcSoundLocked()
        }
    }

    override fun setSpeakerOn(on: Boolean) = audioBridge.setSpeakerOn(on)

    override fun typeReply(text: String, onSent: (Boolean) -> Unit) {
        val socket = activeSocket
        val binding = activeBinding
        if (socket == null || binding == null) return onSent(false)
        provider?.let { return it.type(text, onSent) }
        scope.launch { onSent(wireClient.sendControl(socket, binding, LiveV2ClientControl.TypedInput(text)).isSuccess) }
    }

    /** Answers one open approval. A request is answered once, unless the socket refused to send the answer. */
    override fun decide(requestId: String, approve: Boolean) {
        val (socket, binding) = synchronized(stateLock) {
            val socket = activeSocket ?: return
            val binding = activeBinding ?: return
            if (!record.workCards.decide(requestId, approve)) return
            publishLocked()
            socket to binding
        }
        scope.launch {
            val sent = wireClient.sendControl(socket, binding, LiveV2ClientControl.Decide(requestId, approve))
            if (sent.isFailure) {
                synchronized(stateLock) {
                    if (activeSocket === socket && record.workCards.reopen(requestId)) publishLocked()
                }
            }
        }
    }

    private fun publishLocked() {
        syncRtcSoundLocked()
        val captions = record.captions.items
        val cards = record.workCards.cards
        val shown = shownStateLocked()
        _state.update { it.copy(captions = captions, workCards = cards, sessionState = shown, activeOutputGeneration = record.generation) }
    }

    fun bargeIn() {
        val sendArgs = synchronized(stateLock) {
            val snapshot = _state.value
            if (localState != null) {
                localTurns?.stopSpeaking()
                return
            }
            if (snapshot.sessionState != LiveVoiceV2SessionState.SPEAKING && record.generation == null) return
            val generation = record.cut()
            val socket = activeSocket
            val binding = activeBinding
            mirror.interrupted()
            audioBridge.cutPlayback()
            replies?.isAudible = false
            provider?.cancelReply()
            publishLocked()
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
        mirror.ended()
        teardownSession(targetState = LiveVoiceV2SessionState.IDLE, error = null, notifyHostStop = true)
    }

    /** The microphone rests until the person is back. Whatever the call is doing goes on. */
    fun onBackgrounded() {
        if (!_state.value.isActive) return
        isInBackground = true
        _state.update { it.copy(inputLevel = 0f) }
        applySound()
    }

    fun onForegrounded() {
        if (!isInBackground) return
        isInBackground = false
        // The person may be back from an app that took the audio. A refusal mutes the call again.
        if (isTaken()) changeMute(::giveBack) else applySound()
        audioBridge.reclaimAudio()
        val waiting = synchronized(stateLock) {
            returnsWithApp?.also {
                returnsWithApp = null
                // The phone's own line to the computer comes back at the same moment, and this call needs it first.
                attemptLimit = maxReconnectAttempts + EXTRA_ATTEMPTS_ON_RETURN
                launchConnectLocked(it, reconnectAttempt = 1, retryAfterMs = null)
            }
        }
        if (waiting == null) checkLine()
    }

    /** Android may have frozen the app, and a line that died meanwhile says nothing until it is used. */
    private fun checkLine() {
        val socket = activeSocket ?: return
        val binding = activeBinding ?: return
        val params = lastStartParams ?: return
        scope.launch {
            val answer = wireClient.sendControl(socket, binding, LiveV2ClientControl.Resync(synchronized(stateLock) { record.lastSeq }))
            if (answer.isFailure && activeSocket === socket) {
                handleTransientDrop(params, currentAttempt, LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = true))
            }
        }
    }

    override fun onStop(owner: LifecycleOwner) = onBackgrounded()

    override fun onStart(owner: LifecycleOwner) = onForegrounded()

    fun dispose() {
        teardownSession(
            targetState = LiveVoiceV2SessionState.IDLE,
            error = null,
            notifyHostStop = true,
            useDetachedTeardownScope = true,
        )
        byokObserverJob.cancel()
    }

    private fun launchConnectLocked(
        params: LiveVoiceStartParams,
        reconnectAttempt: Int,
        retryAfterMs: Long?,
    ) {
        sessionJob?.cancel()
        currentAttempt = reconnectAttempt
        if (reconnectAttempt == 0) mirror.connecting(params.targetRef, params.voice, params.model) else mirror.dropped(retryAfterMs)
        _state.update {
            it.copy(
                sessionState = if (reconnectAttempt == 0) LiveVoiceV2SessionState.CONNECTING else LiveVoiceV2SessionState.RECONNECTING,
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

    private suspend fun connectAndRun(params: LiveVoiceStartParams, reconnectAttempt: Int) {
        if (!audioBridge.requestCapturePermission()) {
            failSession(LiveVoiceV2Error(LiveV2ErrorCode.MIC_DENIED, recoverable = false))
            return
        }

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

        val transport = chooseLiveVoiceTransport(params.preferred, capabilities.transports, hasWebRtc = !lacksWebRtc) ?: run {
            // Only WebRTC is left, and this phone has none.
            failSession(LiveVoiceV2Error(LiveV2ErrorCode.TRANSPORT_UNAVAILABLE, recoverable = false, needsWebRtc = true))
            return
        }
        _state.update { it.copy(transport = transport) }
        val pcm = transport.pcmOffer()
        if (pcm != null) return runSession(params, reconnectAttempt, transport, pcm, call = null)

        audioBridge.startCallAudio()
        val call = LiveVoiceWebRtcCall(webRtc!!.open(readsProvider = transport == LiveV2Transport.OPENAI_WEBRTC), scope, ::onMediaEvent)
        val deadline = scope.launch {
            delay(LIVE_WEBRTC_START_TIMEOUT_MS)
            if (!call.isConnected) failSession(LiveVoiceV2Error(LiveV2ErrorCode.HOST_OFFLINE, recoverable = false))
        }
        try {
            synchronized(stateLock) { rtc = call }
            when (val opened = call.open()) {
                is LiveMediaEvent.Offer -> {
                    val offer = transport.webRtcOffer(opened.sdp)
                    if (offer != null) return runSession(params, reconnectAttempt, transport, offer, call)
                    failSession(LiveVoiceV2Error(LiveV2ErrorCode.START_FAILED, recoverable = false))
                }
                // Nothing was opened or sent yet, so another transport is no change of route.
                LiveMediaEvent.Unsupported -> lacksWebRtc = true
                is LiveMediaEvent.Failed -> onMediaLost(opened.code, params, reconnectAttempt)
                else -> failSession(LiveVoiceV2Error(LiveV2ErrorCode.START_FAILED, recoverable = false))
            }
        } finally {
            deadline.cancel()
            call.close()
            synchronized(stateLock) { if (rtc === call) closeRtcLocked() }
        }
        if (lacksWebRtc) connectAndRun(params, reconnectAttempt)
    }

    /** Starts the session with [offer] and follows it to its end. [call] carries its sound when that is WebRTC. */
    private suspend fun runSession(
        params: LiveVoiceStartParams,
        reconnectAttempt: Int,
        transport: LiveV2Transport,
        offer: LiveV2Offer,
        call: LiveVoiceWebRtcCall?,
    ) {
        val started = wireClient.startSession(
            LiveV2StartRequest(
                targetRef = params.targetRef,
                media = offer,
                model = params.model,
                voice = params.voice,
                locale = params.locale,
            ),
        ).getOrElse { err ->
            handleConnectionFailure(params, reconnectAttempt, toVoiceError(err))
            return
        }

        currentCoroutineContext().ensureActive()
        val answer = started.media.answerTo(transport)
        if ((call == null) != (answer == null)) {
            failSession(LiveVoiceV2Error(LiveV2ErrorCode.START_FAILED, recoverable = false))
            return
        }

        val socket = wireClient.openSessionSocket(started.sessionId).getOrElse { err ->
            handleConnectionFailure(params, reconnectAttempt, toVoiceError(err))
            return
        }

        var claimedByActiveState = false
        var uplink: LiveVoicePcmUplink? = null
        try {
            val binding = started.toBinding()
            val session = currentCoroutineContext()
            synchronized(stateLock) {
                // A call that ended meanwhile must not get a session.
                session.ensureActive()
                activeSocket = socket
                activeBinding = binding
                record.startSession(started.sessionId)
                claimedByActiveState = true
            }

            started.media.playbackSampleRateHz?.let { audioBridge.configurePlaybackSuspended(it) }

            if (transport == LiveV2Transport.LOCAL_STT) startLocalTurns()
            if (call != null && answer != null) {
                if (transport == LiveV2Transport.OPENAI_WEBRTC) openProvider(call, socket, params, started)
                call.accept(answer, muted = isMicrophoneResting() || isAudioPaused, speaker = !_state.value.isSpeakerMuted)
            }

            offer.sampleRateHz?.let { rate ->
                val microphone = LiveVoicePcmUplink(scope, wireClient, socket).also { uplink = it }
                val captureOk = microphone.start(audioBridge, rate) { level ->
                    val isOpen = !isMicrophoneResting() && activeSocket === socket
                    if (isOpen) _state.update { it.copy(inputLevel = level) }
                    isOpen
                }
                if (!captureOk) {
                    failSession(LiveVoiceV2Error(LiveV2ErrorCode.MIC_BUSY, recoverable = false))
                    return
                }
                audioBridge.setCaptureMuted(isMicrophoneResting())
            }

            mirror.started(started, isReconnect = reconnectAttempt > 0)
            _state.update {
                it.copy(
                    sessionId = started.sessionId,
                    canType = started.acceptedFeatures.canType || transport == LiveV2Transport.OPENAI_WEBRTC,
                )
            }
            // A WebRTC call is not a call yet: its sound still has to find its way.
            if (call == null || call.isConnected) onConnected()

            var terminalHandled = false
            socket.incomingFrames.collect { frame ->
                if (activeSocket !== socket) return@collect
                when (frame) {
                    is LiveVoiceWsFrame.BinaryAudio -> {
                        val shouldPlay = synchronized(stateLock) { record.mayPlay } && !_state.value.isSpeakerMuted
                        if (shouldPlay) {
                            audioBridge.playAudioChunk(frame.pcm16Bytes)
                        }
                    }
                    is LiveVoiceWsFrame.Text -> {
                        val currentBinding = synchronized(stateLock) { activeBinding } ?: return@collect
                        val decoded = LiveVoiceV2Codec.decodeServerFrame(frame.payload, currentBinding) ?: return@collect
                        terminalHandled = handleServerFrame(socket, decoded, params, reconnectAttempt)
                        if (!terminalHandled) localTurns?.onCaptions(started.sessionId, synchronized(stateLock) { record.captions.current })
                    }
                    is LiveVoiceWsFrame.Closed -> {
                        terminalHandled = true
                        val isNormal = frame.code == 1000 && frame.reason == "client_stop"
                        if (isNormal) {
                            teardownSession(LiveVoiceV2SessionState.IDLE, error = null, notifyHostStop = false)
                        } else {
                            handleTransientDrop(params, reconnectAttempt, LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = true))
                        }
                    }
                }
            }

            // If incomingFrames completed normally without emitting Closed while still active,
            // treat as a transient disconnect so mic capture and UI state never wedge.
            if (!terminalHandled && activeSocket === socket) {
                handleTransientDrop(params, reconnectAttempt, LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = true))
            }
        } finally {
            uplink?.close()
            if (!claimedByActiveState) {
                withContext(NonCancellable) {
                    socket.close(1000, "cancelled_before_attach")
                }
            }
        }
    }

    /** Sound flows. From here on a dropped line is worth a reconnect. */
    private fun onConnected() {
        mirror.connected()
        synchronized(stateLock) {
            connectedAtMs = clockMs()
            attemptLimit = maxReconnectAttempts
            publishLocked()
            _state.update { it.copy(reconnectAttempt = 0, error = null) }
        }
    }

    private fun onMediaEvent(call: LiveVoiceWebRtcCall, event: LiveMediaEvent) {
        if (synchronized(stateLock) { rtc } !== call) return
        when (event) {
            is LiveMediaEvent.Level -> _state.update { it.copy(inputLevel = if (isMicrophoneResting()) 0f else (event.rms * RMS_GAIN).coerceAtMost(1f)) }
            LiveMediaEvent.Connected -> {
                onConnected()
                // The WebView picks an output of its own when its sound starts.
                scope.launch { audioBridge.routeCallAudio() }
            }
            LiveMediaEvent.MicrophoneLost -> changeMute { it.copy(isMuted = true) }
            LiveMediaEvent.ChannelOpen -> provider?.onOpen()
            is LiveMediaEvent.Provider -> provider?.onMessage(event.json)
            is LiveMediaEvent.Failed -> lastStartParams?.let { onMediaLost(event.code, it, currentAttempt) }
            is LiveMediaEvent.Offer, LiveMediaEvent.Unsupported -> onMediaLost(LiveV2ErrorCode.START_FAILED, lastStartParams ?: return, currentAttempt)
        }
    }

    /** A microphone the phone refuses is final. In the background Android refuses it to every app, so that waits. */
    private fun onMediaLost(code: LiveV2ErrorCode, params: LiveVoiceStartParams, attempt: Int) {
        val wasEstablished = attempt > 0 || rtc?.isConnected == true
        if (isInBackground || (code == LiveV2ErrorCode.DISCONNECTED && wasEstablished)) {
            handleTransientDrop(params, attempt, LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = true))
        } else {
            failSession(LiveVoiceV2Error(code, recoverable = false))
        }
    }

    /** The host records an OpenAI call from what its data channel tells this phone. */
    private fun openProvider(call: LiveVoiceWebRtcCall, socket: LiveVoiceWebSocketConnection, params: LiveVoiceStartParams, started: LiveV2StartedSession) {
        val heard = LiveVoiceProviderReplies(
            scope, record,
            change = { work -> synchronized(stateLock) { work(); publishLocked() } },
            onEnd = { if (activeSocket === socket) stop() },
        )
        replies = heard
        provider = openLiveVoiceByokChannel(
            scope, wireClient, socket,
            binding = { activeBinding.takeIf { activeSocket === socket } },
            targetRef = params.targetRef,
            canPropose = socket.showsWork && started.acceptedFeatures.workScopes.isNotEmpty(),
            send = call::sendToProvider,
            listener = heard,
        )
    }

    private fun startLocalTurns() {
        val talk = conversation ?: return
        if (localTurns != null) return
        localTurns = LiveVoiceLocalTurns(scope, talk, speaker(), object : LiveVoiceLocalTurns.Listener {
            override fun onTurn(state: LiveVoiceV2SessionState?) {
                synchronized(stateLock) {
                    if (!_state.value.isActive) return
                    localState = state
                    publishLocked()
                    _state.update { it.copy(inputLevel = 0f) }
                }
                applySound()
            }

            override fun onReply(sessionId: String, said: LiveVoiceV2CaptionItem, text: String, isFinal: Boolean) = synchronized(stateLock) {
                record.captions.answer(sessionId, said, text, isFinal)
                publishLocked()
            }

            override fun isSilenced(): Boolean = _state.value.isSpeakerMuted

            override fun isDeaf(): Boolean = _state.value.isMuted || isInBackground

            override fun onRefused(error: LiveVoiceV2Error) = failSession(error)
        })
    }

    /** Until sound flows the call still connects, whatever the session's first frames say. */
    private fun shownStateLocked(): LiveVoiceV2SessionState = when {
        connectedAtMs == null -> _state.value.sessionState
        localState != null -> localState!!
        // A reply's words arrive well before its sound ends.
        replies?.isAudible == true && !record.isCut && record.phase == LiveVoiceV2SessionState.LISTENING -> LiveVoiceV2SessionState.SPEAKING
        else -> record.phase
    }

    private suspend fun handleServerFrame(
        socket: LiveVoiceWebSocketConnection,
        frame: LiveV2ServerFrame,
        params: LiveVoiceStartParams,
        reconnectAttempt: Int,
    ): Boolean {
        val currentBinding = synchronized(stateLock) {
            val existing = activeBinding ?: return false
            if (frame.scopeRevision < existing.scopeRevision) {
                return false
            }
            if (frame.scopeRevision == existing.scopeRevision) existing else existing.copy(scopeRevision = frame.scopeRevision).also { activeBinding = it }
        }

        // Terminal frames end the session immediately regardless of sequence gap.
        when (val payload = frame.payload) {
            is LiveV2ServerPayload.Closed -> {
                if (payload.code == LiveV2ErrorCode.USER_END) {
                    teardownSession(LiveVoiceV2SessionState.IDLE, error = null, notifyHostStop = false)
                } else if (payload.recoverable || payload.code == LiveV2ErrorCode.DISCONNECTED) {
                    handleTransientDrop(params, reconnectAttempt, LiveVoiceV2Error(payload.code, recoverable = true, retryAfterMs = payload.retryAfterMs))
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
            else -> Unit
        }

        val resyncFrom = synchronized(stateLock) { record.accept(frame).also { publishLocked() } }
        if (resyncFrom != null) wireClient.sendControl(socket, currentBinding, LiveV2ClientControl.Resync(afterSeq = resyncFrom))
        return false
    }

    /** A call that ended while it was starting fails its requests too. That is no reason to start it again. */
    private suspend fun handleConnectionFailure(
        params: LiveVoiceStartParams,
        reconnectAttempt: Int,
        error: LiveVoiceV2Error,
    ) {
        currentCoroutineContext().ensureActive()
        if (error.recoverable && (isInBackground || reconnectAttempt < attemptLimit)) {
            handleTransientDrop(params, reconnectAttempt, error)
        } else {
            failSession(error)
        }
    }

    private fun handleTransientDrop(
        params: LiveVoiceStartParams,
        currentAttempt: Int,
        error: LiveVoiceV2Error,
    ) {
        // A line that held for a while has earned its attempts back.
        val held = connectedAtMs?.let { clockMs() - it >= STABLE_CONNECTION_MS } == true
        val oldSocket = synchronized(stateLock) {
            connectedAtMs = null
            audioBridge.stopCapture()
            audioBridge.cutPlayback()
            val sock = activeSocket
            activeSocket = null
            activeBinding = null
            record.workCards.endSession()
            publishLocked()
            closeRtcLocked()
            sock
        }
        if (oldSocket != null) {
            scope.launch { oldSocket.close(1001, "reconnecting") }
        }
        val nextAttempt = if (held) 1 else currentAttempt + 1
        if (isInBackground) {
            synchronized(stateLock) {
                sessionJob?.cancel()
                sessionJob = null
                returnsWithApp = params
                _state.update { it.copy(sessionState = LiveVoiceV2SessionState.RECONNECTING) }
            }
        } else if (nextAttempt <= attemptLimit) {
            synchronized(stateLock) {
                launchConnectLocked(params, reconnectAttempt = nextAttempt, retryAfterMs = error.retryAfterMs)
            }
        } else {
            failSession(error)
        }
    }

    private fun closeRtcLocked() {
        rtc?.close()
        rtc = null
        provider?.close()
        provider = null
        replies = null
    }

    private fun failSession(error: LiveVoiceV2Error) {
        teardownSession(targetState = LiveVoiceV2SessionState.ERROR, error = error, notifyHostStop = false)
    }

    private fun teardownSession(
        targetState: LiveVoiceV2SessionState,
        error: LiveVoiceV2Error?,
        notifyHostStop: Boolean,
        useDetachedTeardownScope: Boolean = false,
    ) {
        val cleanup = synchronized(stateLock) {
            val jobToCancel = sessionJob
            sessionJob = null
            jobToCancel?.cancel()

            val socket = activeSocket
            val binding = activeBinding
            activeSocket = null
            activeBinding = null
            record.reset()
            val unanswered = record.workCards.endSession()
            closeRtcLocked()
            localTurns?.close()
            localTurns = null
            localState = null
            returnsWithApp = null
            isAudioPaused = false
            connectedAtMs = null
            attemptLimit = maxReconnectAttempts

            audioBridge.releaseAll()

            _state.update {
                it.copy(
                    sessionState = targetState,
                    sessionId = null,
                    inputLevel = 0f,
                    activeOutputGeneration = null,
                    reconnectAttempt = 0,
                    error = error,
                    workCards = record.workCards.cards,
                    canType = false,
                    audioRoute = null,
                    headsetLost = false,
                    isMuted = it.isMutedByPerson,
                )
            }
            Triple(socket, binding, unanswered)
        }

        val (socket, binding, unanswered) = cleanup
        if (socket == null) return
        val farewell = if (!notifyHostStop || binding == null) emptyList() else {
            // A request the person never answered is declined before the session stops.
            unanswered.map { LiveV2ClientControl.Decide(it, approve = false) } + LiveV2ClientControl.Stop
        }
        wireClient.leaveSession(socket, binding, farewell, scope.takeUnless { useDetachedTeardownScope })
    }

    private fun toVoiceError(err: Throwable): LiveVoiceV2Error =
        err as? LiveVoiceV2Error ?: LiveVoiceV2Error(LiveV2ErrorCode.START_FAILED, recoverable = false)

    companion object {
        private const val EXTRA_ATTEMPTS_ON_RETURN = 2
        private const val STABLE_CONNECTION_MS = 10_000L

        /** The page measures plain RMS. The level strip expects the scale of [computePcm16RmsLevel]. */
        private const val RMS_GAIN = 4f
    }
}
