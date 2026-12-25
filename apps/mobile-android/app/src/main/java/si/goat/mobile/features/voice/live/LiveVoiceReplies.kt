package si.goat.mobile.features.voice.live

import android.content.Context
import android.media.AudioAttributes
import android.os.Bundle
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import java.util.Locale
import java.util.UUID
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.launchIn
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.transformLatest
import kotlinx.coroutines.flow.transformWhile
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedAnswerPhase
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ComposerDispatchMode
import si.goat.mobile.features.threads.detail.ComposerDispatchModeContext

/** Sends what was said to the call's conversation as an ordinary message and waits for the reply. */
internal interface LiveVoiceConversation {
    /** Keeps the conversation loaded for as long as [scope] runs. */
    fun follow(scope: CoroutineScope)

    /**
     * The reply, or null when the agent stopped without one. [onProgress] gets the reply so far.
     * Throws [LiveVoiceV2Error] when the message could not be sent.
     */
    suspend fun ask(text: String, onProgress: (String) -> Unit): String?
}

/** Reads a reply aloud. */
internal interface LiveVoiceSpeaker {
    /** Returns when the words were spoken, were stopped, or cannot be spoken on this phone. */
    suspend fun speak(text: String)
    fun stop()
    fun release()
}

internal object SilentLiveVoiceSpeaker : LiveVoiceSpeaker {
    override suspend fun speak(text: String) = Unit
    override fun stop() = Unit
    override fun release() = Unit
}

/** The thread in a call's target, also the thread of a bot's open chat. */
internal fun liveVoiceConversationThreadId(targetRef: String): String? =
    targetRef.substringAfterLast("thread:", missingDelimiterValue = "").trim().takeIf { it.isNotEmpty() && ':' !in it }

/** How far the conversation got with one spoken message. */
internal data class LiveVoiceAnswer(val isReceived: Boolean, val text: String?, val isDone: Boolean)

/** Reads the answer to [said] from a thread. [known] are the messages that were there before it was sent. */
internal fun readLiveVoiceAnswer(snapshot: ThreadDetailSnapshot, known: Set<String>, said: String): LiveVoiceAnswer {
    // The feed lists the newest item first.
    // Older messages with the same words can load while the call runs, so the newest one counts.
    val askedAt = snapshot.items.indexOfFirst { it.kind == ThreadMessageKind.USER && it.id !in known && !it.isInternalDelivery && it.body.isSameSpeech(said) }
    if (askedAt < 0) {
        val waiting = snapshot.outbox.lastOrNull { it.id !in known && it.text.isSameSpeech(said) }
        // A message the computer refused stays in the thread for the person to see. No answer to it will come.
        return LiveVoiceAnswer(isReceived = waiting != null, text = null, isDone = waiting?.status == OutboxStatus.FAILED)
    }
    val runId = snapshot.items[askedAt].runId
    val since = snapshot.items.subList(0, askedAt)
    val replies = since.filter { item ->
        item.kind == ThreadMessageKind.ASSISTANT && !item.isReasoning && !item.isNotificationAck && item.body.isNotBlank() &&
            (runId == null || item.runId == null || item.runId == runId)
    }
    val answer = replies.firstOrNull { it.phase != ThreadFeedAnswerPhase.COMMENTARY } ?: replies.firstOrNull()
    val run = snapshot.runBoundaries.lastOrNull { it.runId == runId }
    val isDone = if (run != null) run.finishedAtEpochMs != null else !snapshot.isStreaming && answer.isComplete()
    return LiveVoiceAnswer(isReceived = true, text = answer?.body?.trim(), isDone = isDone)
}

private fun ThreadFeedItem?.isComplete(): Boolean = this != null && !isStreaming

private val WHITESPACE = Regex("\\s+")

private fun String.isSameSpeech(other: String): Boolean = trim().replace(WHITESPACE, " ") == other.trim().replace(WHITESPACE, " ")

internal class ThreadLiveVoiceConversation(
    private val coreClient: GoatCoreClient,
    environmentId: String,
    threadId: String,
) : LiveVoiceConversation {
    private val key = coreClient.threadKey(environmentId, threadId)

    /** One subscription for the whole call. Asking for the thread again would tell the computer that its screen was opened. */
    private val thread by lazy { coreClient.observeThread(key) }

    override fun follow(scope: CoroutineScope) {
        thread.launchIn(scope)
    }

    @OptIn(ExperimentalCoroutinesApi::class) // transformLatest
    override suspend fun ask(text: String, onProgress: (String) -> Unit): String? {
        val known = thread.value?.let { before -> (before.items.map { it.id } + before.outbox.map { it.id }).toSet() }.orEmpty()
        // A turn that already runs is not disturbed. What was said waits for it, as in React Native.
        val sent = withContext(ComposerDispatchModeContext(ComposerDispatchMode.QUEUE)) {
            coreClient.sendMessageWithOptions(key, text, ComposerSelection(), emptyList())
        }
        when (sent) {
            // A saved message goes out by itself as soon as the line allows. Saying it again would send it twice.
            CoreActionResult.Accepted, is CoreActionResult.QueuedOffline -> Unit
            is CoreActionResult.Unavailable -> throw LiveVoiceV2Error(LiveV2ErrorCode.HOST_OFFLINE, false)
            is CoreActionResult.Rejected -> throw LiveVoiceV2Error(LiveV2ErrorCode.NOT_ALLOWED, false, detail = sent.message)
        }
        // The turn itself may take as long as it needs, also when it waits behind another one. Only a message that is nowhere to be
        // found, because it was lost or the person took it back, ends the wait (RN liveReply.ts).
        var wasReceived = false
        var answer: String? = null
        thread.map { it to it?.let { snapshot -> readLiveVoiceAnswer(snapshot, known, text) } }
            .map { (snapshot, read) -> read?.takeIf { it.isReceived || snapshot?.isStreaming == true } }
            .distinctUntilChanged()
            .transformLatest { read ->
                if (read == null) delay(MISSING_TIMEOUT_MS)
                emit(read)
            }
            .transformWhile { read ->
                if (read != null) emit(read)
                read != null && !read.isDone
            }
            .collect { read ->
                wasReceived = wasReceived || read.isReceived
                if (read.text != null && read.text != answer) onProgress(read.text)
                answer = read.text
            }
        if (!wasReceived) throw LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, false)
        return answer
    }

    private companion object {
        const val MISSING_TIMEOUT_MS = 180_000L
    }
}

/** What a person would read out: no code, no link addresses and no formatting marks. */
internal fun spokenLiveVoiceText(markdown: String): String = markdown
    .replace(Regex("```[\\s\\S]*?(```|$)"), " ")
    .replace(Regex("!?\\[([^\\]]*)\\]\\([^)]*\\)"), "$1")
    .replace(Regex("https?://\\S+"), " ")
    .replace(Regex("(?m)^\\s*(#{1,6}|>|[-*+])\\s+"), "")
    .replace(Regex("[*~`|]+"), "")
    .replace(Regex("_+"), " ")
    .replace(Regex("[ \\t]+"), " ")
    .replace(Regex("\\n\\s*\\n+"), "\n")
    .trim()
    .take(MAX_SPOKEN_CHARS)

/** RN speaks at most this much, and Android's speech engines refuse more than 4000. */
private const val MAX_SPOKEN_CHARS = 3_500
private const val ENGINE_START_TIMEOUT_MS = 5_000L
private const val SPEECH_CHECK_MS = 1_000L
private const val MAX_SILENT_CHECKS = 5

/** The phone's own speech engine. It starts with the first reply and plays where the call plays. */
internal class AndroidLiveVoiceSpeaker(private val context: Context) : LiveVoiceSpeaker {
    private var engine: TextToSpeech? = null

    /** Counts the stops, so one that comes while the engine still starts is not lost. */
    @Volatile
    private var stops = 0
    private var isReady = CompletableDeferred<Boolean>()

    /** The end of the words being read. An engine whose service went away never reports it, so [stop] does. */
    @Volatile
    private var reading: CompletableDeferred<Unit>? = null

    private suspend fun ready(): TextToSpeech? {
        val current = engine ?: TextToSpeech(context.applicationContext) { status -> isReady.complete(status == TextToSpeech.SUCCESS) }.also { created ->
            engine = created
            created.setAudioAttributes(
                AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build(),
            )
        }
        // An engine that never answers must not hold up the call.
        return current.takeIf { withTimeoutOrNull(ENGINE_START_TIMEOUT_MS) { isReady.await() } == true }
    }

    override suspend fun speak(text: String) {
        val words = spokenLiveVoiceText(text)
        if (words.isEmpty()) return
        val stopsBefore = stops
        val speech = ready() ?: return
        speech.language = Locale.getDefault()
        val id = UUID.randomUUID().toString()
        val done = CompletableDeferred<Unit>()
        // The end of older words can arrive late, and it must not open the microphone while these are read.
        val finish = { ended: String? -> if (ended == id) done.complete(Unit) }
        speech.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
            override fun onStart(utteranceId: String?) = Unit
            override fun onError(utteranceId: String?, errorCode: Int) { finish(utteranceId) }
            override fun onDone(utteranceId: String?) { finish(utteranceId) }
            override fun onStop(utteranceId: String?, interrupted: Boolean) { finish(utteranceId) }

            @Deprecated("Android calls it before version 5.0 only")
            override fun onError(utteranceId: String?) { finish(utteranceId) }
        })
        reading = done
        var isOver = false
        try {
            if (stops != stopsBefore) return
            if (speech.speak(words, TextToSpeech.QUEUE_FLUSH, Bundle(), id) != TextToSpeech.SUCCESS) return
            var silentChecks = 0
            while (withTimeoutOrNull(SPEECH_CHECK_MS) { done.await() } == null) {
                // The engine's service can be gone, and then nobody reports the end. A slow start is not that.
                silentChecks = if (speech.isSpeaking) 0 else silentChecks + 1
                if (silentChecks == MAX_SILENT_CHECKS) return
            }
            isOver = stops == stopsBefore
        } finally {
            reading = null
            // The engine may still start: a stop came just before it took the words, or it was given up.
            if (!isOver) speech.stop()
        }
    }

    override fun stop() {
        stops++
        reading?.complete(Unit)
        engine?.stop()
    }

    override fun release() {
        engine?.shutdown()
        engine = null
        isReady = CompletableDeferred()
    }
}
