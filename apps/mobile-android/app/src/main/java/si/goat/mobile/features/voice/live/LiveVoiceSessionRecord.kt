package si.goat.mobile.features.voice.live

/** What a call was started with. A reconnect and Try again start it the same way. */
internal data class LiveVoiceStartParams(
    val targetRef: String,
    val preferred: LiveV2Transport?,
    val model: String?,
    val voice: String?,
    val locale: String?,
)

/**
 * What the computer said about one call: its captions, its work, and which reply may be heard. Frames come in order, and a gap
 * asks for a snapshot once (RN `liveV2.ts`). Not thread safe: the call's lock guards it.
 */
internal class LiveVoiceSessionRecord(private val onCut: () -> Unit) {
    val captions = LiveVoiceCaptionBook()
    val workCards = LiveVoiceWorkCardReducer()

    var lastSeq = 0L
        private set
    private var needsResync = false
    private var resyncRequestedAtSeq = -1L

    /** LISTENING, THINKING or SPEAKING. */
    var phase = LiveVoiceV2SessionState.LISTENING

    /** The reply that plays now. */
    var generation: String? = null
        private set
    private var cutGeneration: String? = null

    /** The reply was stopped. Nothing is heard until another one starts. */
    var isCut = false
        private set

    val mayPlay: Boolean get() = !isCut && generation != null

    fun startSession(sessionId: String) {
        captions.startSession(sessionId)
        reset()
    }

    fun reset() {
        lastSeq = 0L
        needsResync = false
        resyncRequestedAtSeq = -1L
        phase = LiveVoiceV2SessionState.LISTENING
        generation = null
        liftCut()
    }

    /** The person stopped the reply. Returns it, so the computer can be told. */
    fun cut(): String? {
        val stopped = generation
        cutGeneration = stopped
        isCut = true
        generation = null
        phase = LiveVoiceV2SessionState.LISTENING
        return stopped
    }

    fun liftCut() {
        isCut = false
        cutGeneration = null
    }

    /** Returns the sequence to ask a snapshot from, once for each gap. */
    fun accept(frame: LiveV2ServerFrame): Long? {
        val payload = frame.payload
        if (payload is LiveV2ServerPayload.Snapshot) {
            restore(payload.snapshot)
            return null
        }
        if (frame.seq <= lastSeq) return null
        if (frame.seq > lastSeq + 1L) {
            needsResync = true
            if (resyncRequestedAtSeq == lastSeq) return null
            resyncRequestedAtSeq = lastSeq
            return lastSeq
        }
        if (needsResync) return null
        lastSeq = frame.seq
        when (payload) {
            is LiveV2ServerPayload.Caption -> apply(payload.caption, frame.seq)
            is LiveV2ServerPayload.Phase -> apply(payload.phase)
            is LiveV2ServerPayload.Work -> workCards.apply(payload.work, frame.seq)
            else -> Unit
        }
        return null
    }

    private fun apply(caption: LiveV2Caption, seq: Long) {
        if (caption.op == LiveV2CaptionOp.INTERRUPT) cutByHost(caption.outputGeneration)
        captions.apply(caption, seq)
    }

    private fun apply(next: LiveV2Phase) {
        val playing = next.outputGeneration
        if (next.output == LiveV2OutputPhase.PLAYING) {
            if (if (playing == null) isCut else playing == cutGeneration) return
            if (playing != null) liftCut()
        }
        if (next.output == LiveV2OutputPhase.CUT) cutByHost(playing)
        phase = when {
            next.input == LiveV2InputPhase.SPEECH -> LiveVoiceV2SessionState.LISTENING
            next.output == LiveV2OutputPhase.PLAYING -> LiveVoiceV2SessionState.SPEAKING
            next.output == LiveV2OutputPhase.THINKING -> LiveVoiceV2SessionState.THINKING
            else -> LiveVoiceV2SessionState.LISTENING
        }
        generation = playing.takeIf { next.output == LiveV2OutputPhase.PLAYING }
    }

    private fun cutByHost(stopped: String?) {
        cutGeneration = stopped ?: cutGeneration
        isCut = true
        onCut()
    }

    private fun restore(snapshot: LiveV2Snapshot) {
        if (snapshot.throughSeq < lastSeq) return
        if (snapshot.throughSeq == lastSeq && !needsResync && lastSeq != 0L) return
        captions.restore(snapshot)
        workCards.restore(snapshot.jobs, snapshot.throughSeq)
        lastSeq = snapshot.throughSeq
        needsResync = false
        resyncRequestedAtSeq = -1L
        val playing = snapshot.generations.lastOrNull()?.takeIf { !it.cut }?.outputGeneration
        if (playing != null && playing != cutGeneration) liftCut()
        generation = playing.takeUnless { isCut }
        phase = if (generation != null) LiveVoiceV2SessionState.SPEAKING else LiveVoiceV2SessionState.LISTENING
    }
}
