package si.goat.mobile.features.voice.live

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch

/**
 * A call over the computer's own speech recognition. That session only writes down what was said, so each finished utterance
 * goes to the conversation as a message and its reply is read aloud, one turn at a time (RN `liveConversation.ts`). The
 * microphone rests during a turn. Otherwise the call would hear its own reply and send that too.
 */
@OptIn(ExperimentalCoroutinesApi::class) // Channel.isEmpty
internal class LiveVoiceLocalTurns(
    scope: CoroutineScope,
    private val conversation: LiveVoiceConversation,
    private val speaker: LiveVoiceSpeaker,
    private val listener: Listener,
) {
    interface Listener {
        /** THINKING or SPEAKING while a turn runs. Null when the call listens again. */
        fun onTurn(state: LiveVoiceV2SessionState?)
        fun onReply(sessionId: String, said: LiveVoiceV2CaptionItem, text: String, isFinal: Boolean)
        fun isSilenced(): Boolean

        /** The person muted the call or left the app. What arrives now was cut off by that and is not sent. */
        fun isDeaf(): Boolean
        fun onRefused(error: LiveVoiceV2Error)
    }

    private class Said(val sessionId: String, val caption: LiveVoiceV2CaptionItem)

    private val taken = HashSet<Triple<String, String, String>>()
    private val waiting = Channel<Said>(Channel.UNLIMITED)
    private val job: Job = scope.launch {
        conversation.follow(this)
        for (said in waiting) {
            try {
                answer(said)
            } catch (_: CancellationException) {
                // Only the end of the call ends the turns. A reply that was given up is no reason to keep the microphone closed.
                ensureActive()
            } catch (error: Exception) {
                listener.onRefused(error as? LiveVoiceV2Error ?: LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = false))
                break
            }
            if (waiting.isEmpty) listener.onTurn(null)
        }
    }

    /** Takes every finished utterance once. The session repeats the older ones with each snapshot. */
    fun onCaptions(sessionId: String, captions: List<LiveVoiceV2CaptionItem>) {
        for (caption in captions) {
            if (caption.role != LiveV2Role.USER || !caption.isFinal || caption.text.isBlank()) continue
            if (taken.add(Triple(sessionId, caption.turnId, caption.segmentId)) && !listener.isDeaf()) {
                // At once, so nothing more is heard while the message is on its way.
                listener.onTurn(LiveVoiceV2SessionState.THINKING)
                waiting.trySend(Said(sessionId, caption))
            }
        }
    }

    private suspend fun answer(said: Said) {
        listener.onTurn(LiveVoiceV2SessionState.THINKING)
        val reply = conversation.ask(said.caption.text.trim()) { listener.onReply(said.sessionId, said.caption, it, isFinal = false) }?.takeIf(String::isNotBlank) ?: return
        listener.onReply(said.sessionId, said.caption, reply, isFinal = true)
        if (listener.isSilenced()) return
        listener.onTurn(LiveVoiceV2SessionState.SPEAKING)
        speaker.speak(reply)
    }

    /** Ends the reply that is being read. The call listens again. */
    fun stopSpeaking() = speaker.stop()

    fun close() {
        job.cancel()
        waiting.close()
        speaker.release()
    }
}
