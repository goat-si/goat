package si.goat.mobile.features.voice.live

import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

/** One event of the provider's own channel, as the host records it (LiveV2ProviderEvent in live_voice_v2.rs). */
sealed interface LiveV2ProviderEvent {
    data class SpeechStart(val itemId: String) : LiveV2ProviderEvent
    data class SpeechEnd(val itemId: String) : LiveV2ProviderEvent
    data class Delta(val itemId: String, val responseId: String?, val role: LiveV2Role, val delta: String) : LiveV2ProviderEvent
    data class Final(val itemId: String, val responseId: String?, val role: LiveV2Role, val text: String) : LiveV2ProviderEvent
    data class ToolProposal(val callId: String, val targetRef: String, val goal: String) : LiveV2ProviderEvent
}

/** Null when the host would refuse the event. */
internal fun encodeLiveV2ProviderEvent(event: LiveV2ProviderEvent): JSONObject? {
    fun id(value: String?) = value?.takeIf { it.isNotBlank() && withinCodePoints(it, LIVE_V2_MAX_ID) }
    fun words(type: String, field: String, item: String, response: String?, role: LiveV2Role, text: String): JSONObject? {
        // The host takes an assistant's words only with the reply they belong to.
        if (role == LiveV2Role.ASSISTANT && id(response) == null) return null
        return JSONObject().put("type", type).put("itemId", id(item) ?: return null).put("role", role.wireValue)
            .put(field, boundedProviderText(text)).apply { id(response)?.let { put("responseId", it) } }
    }
    return when (event) {
        is LiveV2ProviderEvent.SpeechStart -> JSONObject().put("type", "speech_start").put("itemId", id(event.itemId) ?: return null)
        is LiveV2ProviderEvent.SpeechEnd -> JSONObject().put("type", "speech_end").put("itemId", id(event.itemId) ?: return null)
        is LiveV2ProviderEvent.Delta -> words("delta", "delta", event.itemId, event.responseId, event.role, event.delta)
        is LiveV2ProviderEvent.Final -> words("final", "text", event.itemId, event.responseId, event.role, event.text)
        is LiveV2ProviderEvent.ToolProposal -> JSONObject().put("type", "tool_proposal").put("callId", id(event.callId) ?: return null)
            .put("targetRef", id(event.targetRef) ?: return null)
            .put("goal", event.goal.takeIf { it.isNotBlank() && withinCodePoints(it, LIVE_V2_MAX_TEXT) } ?: return null)
    }
}

/** A longer text would cost the whole frame, so its end goes instead. */
private fun boundedProviderText(text: String): String {
    var end = if (withinCodePoints(text, LIVE_V2_MAX_TEXT)) text.length else text.offsetByCodePoints(0, LIVE_V2_MAX_TEXT)
    while (text.substring(0, end).toByteArray(Charsets.UTF_8).size > MAX_PROVIDER_TEXT_BYTES) end = text.offsetByCodePoints(end, -64)
    return text.substring(0, end)
}

private const val MAX_PROVIDER_TEXT_BYTES = LIVE_V2_CLIENT_MAX_BYTES - 4 * 1024
private const val MAX_CANCELLED_REPLIES = 64

/** What the screen and the sound follow while the provider talks to this phone directly. */
internal interface LiveVoiceByokListener {
    fun onReplyStarted()

    /** The reply can be heard, or no longer. Its words arrive well before its sound ends. */
    fun onReplyAudible(audible: Boolean)
    fun onThinking()
    fun onReplyDone()
    fun onEndCallRequested()
}

/**
 * The "oai-events" channel of an OpenAI call (Web `liveVoiceByokChannel.ts`, the parts of the v2 wire). The host records what is
 * said, so every transcript goes to it as a provider event. Its instructions and the thread's history are already in the call.
 */
internal class LiveVoiceByokChannel(
    private val targetRef: String,
    /** The host takes a message for this target, and this connection can show the person its approval card. */
    private val canPropose: Boolean,
    private val send: (JSONObject) -> Unit,
    private val forward: (event: LiveV2ProviderEvent, onSettled: ((delivered: Boolean) -> Unit)?) -> Unit,
    private val listener: LiveVoiceByokListener,
    private val onClose: () -> Unit,
) {
    private var currentReplyId: String? = null
    private val cancelledReplies = LinkedHashSet<String>()

    /** What was already said still goes to the host. */
    fun close() = onClose()

    fun onOpen() = send(
        JSONObject().put("type", "session.update").put(
            "session",
            JSONObject().put("type", "realtime").put("tools", tools()).put("tool_choice", "auto"),
        ),
    )

    private fun tools() = JSONArray().apply {
        if (canPropose) {
            put(
                tool(
                    MESSAGE_TOOL,
                    "Propose sending a message to the conversation this call belongs to. The person approves it on screen first.",
                    JSONObject().put("text", JSONObject().put("type", "string")),
                    JSONArray().put("text"),
                ),
            )
        }
        put(tool(END_TOOL, "End the active Live Voice call after saying goodbye.", JSONObject(), JSONArray()))
    }

    private fun tool(name: String, description: String, properties: JSONObject, required: JSONArray) = JSONObject()
        .put("type", "function").put("name", name).put("description", description)
        .put("parameters", JSONObject().put("type", "object").put("properties", properties).put("required", required))

    fun onMessage(raw: String) {
        val event = runCatching { JSONObject(raw) }.getOrNull() ?: return
        val item = event.optStringOrNull("item_id").orEmpty()
        when (val type = event.optStringOrNull("type")) {
            "input_audio_buffer.speech_started" -> if (item.isNotBlank()) forward(LiveV2ProviderEvent.SpeechStart(item), null)
            "input_audio_buffer.speech_stopped" -> {
                listener.onThinking()
                if (item.isNotBlank()) forward(LiveV2ProviderEvent.SpeechEnd(item), null)
            }
            "response.created" -> event.optJSONObject("response")?.optStringOrNull("id")?.let { id ->
                currentReplyId = id
                listener.onReplyStarted()
            }
            "output_audio_buffer.started" -> listener.onReplyAudible(true)
            "output_audio_buffer.stopped" -> listener.onReplyAudible(false)
            "output_audio_buffer.cleared" -> {
                (event.optStringOrNull("response_id") ?: currentReplyId)?.let(::markCancelled)
                listener.onReplyAudible(false)
            }
            "response.done" -> onDone(event.optJSONObject("response"))
            "response.function_call_arguments.done" -> onToolCall(event)
            null -> Unit
            else -> onTranscript(type, item, event)
        }
    }

    private fun onTranscript(type: String, item: String, event: JSONObject) {
        val isAssistant = type.startsWith("response.")
        if (!isAssistant && !type.startsWith("conversation.item.input_audio_transcription.")) return
        val replyId = event.optStringOrNull("response_id")?.takeIf(String::isNotBlank)
        // A cancelled reply's late words never reach the screen.
        if (replyId != null && replyId in cancelledReplies) return
        val itemId = item.ifBlank { replyId } ?: return
        val role = if (isAssistant) LiveV2Role.ASSISTANT else LiveV2Role.USER
        forward(
            if (type.endsWith(".delta")) {
                LiveV2ProviderEvent.Delta(itemId, replyId, role, event.optStringOrNull("delta").orEmpty())
            } else {
                LiveV2ProviderEvent.Final(itemId, replyId, role, event.optStringOrNull("transcript").orEmpty())
            },
            null,
        )
    }

    private fun onDone(response: JSONObject?) {
        val id = response?.optStringOrNull("id")
        if (id != null && response.optStringOrNull("status") in setOf("cancelled", "failed")) markCancelled(id)
        // Another reply may already be running.
        if (id == null || id == currentReplyId) {
            currentReplyId = null
            listener.onReplyDone()
        }
    }

    private fun onToolCall(event: JSONObject) {
        val callId = event.optStringOrNull("call_id")?.takeIf(String::isNotBlank) ?: return
        when (event.optStringOrNull("name")) {
            END_TOOL -> {
                answerTool(callId, JSONObject().put("ok", true).put("ending", true), reply = false)
                listener.onEndCallRequested()
            }
            MESSAGE_TOOL -> propose(callId, event.optStringOrNull("arguments"))
            else -> answerTool(callId, JSONObject().put("error", "Unsupported tool"))
        }
    }

    private fun propose(callId: String, arguments: String?) {
        val text = runCatching { JSONObject(arguments.orEmpty()).optStringOrNull("text") }.getOrNull()?.trim().orEmpty()
        fun refuse(error: String) = answerTool(callId, JSONObject().put("ok", false).put("error", error))
        if (!canPropose) return refuse("not_available_in_this_call")
        if (text.isEmpty()) return refuse("empty_request")
        // The host refuses a longer request (dispatch.rs prepare).
        if (!withinCodePoints(text, 240) || text.lines().size > 5 || '\r' in text) return refuse("request_too_long")
        // The model hears "waiting for approval" only once the host has the request.
        forward(LiveV2ProviderEvent.ToolProposal(callId, targetRef, text)) { delivered ->
            if (delivered) answerTool(callId, JSONObject().put("ok", true).put("status", "waiting_for_on_screen_approval")) else refuse("not_connected")
        }
    }

    private fun answerTool(callId: String, output: JSONObject, reply: Boolean = true) {
        val item = JSONObject().put("type", "function_call_output").put("call_id", callId).put("output", output.toString())
        send(JSONObject().put("type", "conversation.item.create").put("item", item))
        if (reply) send(JSONObject().put("type", "response.create"))
    }

    /** The person stopped the reply. The provider stops too, and drops what it had already prepared. */
    fun cancelReply() {
        currentReplyId?.let(::markCancelled)
        send(JSONObject().put("type", "response.cancel"))
        send(JSONObject().put("type", "output_audio_buffer.clear"))
    }

    /** Typed words are a turn of the person like spoken ones, so the host records them too. */
    fun type(text: String, onSent: (Boolean) -> Unit) {
        val words = text.trim()
        if (words.isEmpty() || !withinCodePoints(words, LIVE_V2_MAX_TEXT)) return onSent(false)
        forward(LiveV2ProviderEvent.Final("typed-${UUID.randomUUID()}", null, LiveV2Role.USER, words)) { delivered ->
            if (delivered) {
                val content = JSONArray().put(JSONObject().put("type", "input_text").put("text", words))
                val item = JSONObject().put("type", "message").put("role", "user").put("content", content)
                send(JSONObject().put("type", "conversation.item.create").put("item", item))
                send(JSONObject().put("type", "response.create"))
            }
            onSent(delivered)
        }
    }

    private fun markCancelled(id: String) {
        cancelledReplies += id
        if (cancelledReplies.size > MAX_CANCELLED_REPLIES) cancelledReplies.remove(cancelledReplies.first())
    }

    private companion object {
        const val MESSAGE_TOOL = "send_to_conversation"
        const val END_TOOL = "end_call"
    }
}

/** The channel of one call, with one sender that keeps its events in the order they were said. */
internal fun openLiveVoiceByokChannel(
    scope: CoroutineScope,
    wireClient: LiveVoiceV2WireClient,
    socket: LiveVoiceWebSocketConnection,
    /** Null once the session is over. */
    binding: () -> LiveV2Binding?,
    targetRef: String,
    canPropose: Boolean,
    send: (String) -> Unit,
    listener: LiveVoiceByokListener,
): LiveVoiceByokChannel {
    val events = Channel<Pair<LiveV2ProviderEvent, ((Boolean) -> Unit)?>>(Channel.UNLIMITED)
    scope.launch {
        for ((event, onSettled) in events) {
            val current = binding()
            val isSent = current != null && wireClient.sendControl(socket, current, LiveV2ClientControl.ProviderEvent(event)).isSuccess
            onSettled?.invoke(isSent)
            if (current == null) break
        }
    }
    return LiveVoiceByokChannel(targetRef, canPropose, { send(it.toString()) }, { event, onSettled -> events.trySend(event to onSettled) }, listener) { events.close() }
}

private const val GOODBYE_TIMEOUT_MS = 10_000L

/** Follows the replies of an OpenAI call, whose words arrive well before their sound ends. */
internal class LiveVoiceProviderReplies(
    private val scope: CoroutineScope,
    private val record: LiveVoiceSessionRecord,
    /** Runs a change under the call's lock and shows it. */
    private val change: (() -> Unit) -> Unit,
    private val onEnd: () -> Unit,
) : LiveVoiceByokListener {
    @Volatile
    var isAudible = false
    private var endsAfterReply = false

    override fun onReplyStarted() = change {
        // What the person stopped was the reply before this one.
        record.liftCut()
        record.phase = LiveVoiceV2SessionState.THINKING
    }

    override fun onReplyAudible(audible: Boolean) {
        change { isAudible = audible }
        if (!audible && endsAfterReply) onEnd()
    }

    override fun onThinking() = change { record.phase = LiveVoiceV2SessionState.THINKING }

    override fun onReplyDone() = change { record.phase = LiveVoiceV2SessionState.LISTENING }

    override fun onEndCallRequested() {
        if (!isAudible) return onEnd()
        // The goodbye is still being said.
        endsAfterReply = true
        scope.launch {
            delay(GOODBYE_TIMEOUT_MS)
            onEnd()
        }
    }
}
