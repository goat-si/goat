package si.goat.mobile.features.voice.live

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** Longer than the 35 seconds the host itself allows for a start (realtime/http.rs), as in React Native. */
internal const val LIVE_WEBRTC_START_TIMEOUT_MS = 40_000L

/** One WebRTC connection of a call: its offer, then its sound, until it closes. A reconnect makes a new one. */
internal class LiveVoiceWebRtcCall(
    private val peer: LiveVoiceWebRtcPeer,
    scope: CoroutineScope,
    private val onEvent: (LiveVoiceWebRtcCall, LiveMediaEvent) -> Unit,
) {
    private data class Sound(val muted: Boolean, val speaker: Boolean, val cut: Boolean)

    private val opening = CompletableDeferred<LiveMediaEvent>()
    private var sound: Sound? = null

    /** Sound flows both ways. */
    @Volatile
    var isConnected = false
        private set

    private val reader: Job = scope.launch {
        peer.events.collect { event ->
            if (event == LiveMediaEvent.Connected) isConnected = true
            if (!opening.complete(event)) onEvent(this@LiveVoiceWebRtcCall, event)
        }
    }

    /** The offer, or why there is none. */
    suspend fun open(): LiveMediaEvent = opening.await()

    /** Mute travels with the answer, so the microphone never opens before it is known. */
    fun accept(answer: String, muted: Boolean, speaker: Boolean) {
        sound = Sound(muted, speaker, cut = false)
        peer.send(LiveMediaCommand(answer = answer, mute = muted, speaker = speaker, cut = false))
    }

    fun setSound(muted: Boolean, speaker: Boolean, cut: Boolean) {
        val next = Sound(muted, speaker, cut)
        if (sound == null || sound == next) return
        sound = next
        peer.send(LiveMediaCommand(mute = muted, speaker = speaker, cut = cut))
    }

    fun sendToProvider(json: String) = peer.send(LiveMediaCommand(provider = json))

    fun close() {
        reader.cancel()
        peer.close()
    }
}
