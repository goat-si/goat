package si.goat.mobile.features.voice.live

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import org.json.JSONObject

/** The microphone of a call whose sound travels over its own socket. */
internal class LiveVoicePcmUplink(
    scope: CoroutineScope,
    wireClient: LiveVoiceV2WireClient,
    socket: LiveVoiceWebSocketConnection,
) {
    /** On a slow line the oldest sound goes, so the call does not fall behind. */
    private val chunks = Channel<ByteArray>(capacity = 32, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    private val sender: Job = scope.launch {
        for (chunk in chunks) wireClient.sendAudioChunk(socket, chunk)
    }

    /** False when the phone gives no microphone. [accepts] gets each level and says whether its sound may go out. */
    suspend fun start(audioBridge: LiveVoiceAudioBridge, sampleRateHz: Int, accepts: (level: Float) -> Boolean): Boolean =
        audioBridge.startCaptureSuspended(sampleRateHz) { chunk, level ->
            if (accepts(level.coerceIn(0f, 1f))) chunks.trySend(chunk)
        }

    fun close() {
        chunks.close()
        sender.cancel()
    }
}

/** Tells the Rust client core what the call does. The call never waits for its answer. */
internal class LiveVoiceCoreMirror(private val core: RustWave2LiveVoiceAdapter) {
    private fun event(type: String, fill: JSONObject.() -> Unit = {}) {
        runCatching { core.dispatchEventJson(JSONObject().put("type", type).apply(fill).toString()) }
    }

    fun connecting(targetRef: String, voice: String?, model: String?) = event("begin_connect") {
        put("targetRef", targetRef)
        voice?.let { put("voice", it) }
        model?.let { put("model", it) }
    }

    fun dropped(retryAfterMs: Long?) = event("transport_dropped") {
        put("recoverable", true)
        retryAfterMs?.let { put("retryAfterMs", it) }
    }

    fun started(session: LiveV2StartedSession, isReconnect: Boolean) =
        event(if (isReconnect) "reconnect_succeeded" else "session_started") { put("started", liveV2StartedSessionJson(session)) }

    fun connected() = event("media_connected")

    fun muted(muted: Boolean) {
        runCatching { core.setMuted(muted) }
    }

    fun interrupted() {
        runCatching { core.triggerBargeIn("user_barge_in") }
    }

    fun ended() {
        runCatching { core.endSession("user_end") }
    }
}
