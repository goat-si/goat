package si.goat.mobile.features.threads.detail

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioManager
import android.os.Handler
import android.os.Looper
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import java.util.Locale
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** The phone's voice. Callbacks come on the main thread, and none comes after [stop]. */
internal interface ThreadSpeechEngine {
    fun speak(chunks: List<String>, locale: Locale, onEnd: () -> Unit, onError: () -> Unit)
    fun stop()

    /** Lets go of the engine. The next [speak] starts it again. */
    fun release()
}

/** [readingKey] is the message being read. [failedKey] is one that could not be, until somebody was told. */
internal data class ThreadReadAloudState(val readingKey: String? = null, val failedKey: String? = null)

/** Reads one message at a time (apps/web/src/speech/readAloudManager.ts). Used on the main thread only. */
internal class ThreadReadAloud(private val engine: ThreadSpeechEngine) {
    private val mutable = MutableStateFlow(ThreadReadAloudState())
    val state: StateFlow<ThreadReadAloudState> = mutable.asStateFlow()
    private var turn = 0
    private var reader: Any? = null

    /** Starts reading [key], in place of any other message. [screen] is the thread on screen that asked. */
    fun read(screen: Any, key: String, markdown: String, ui: Locale, codeSummary: String) {
        engine.stop()
        reader = screen
        val mine = ++turn
        val spoken = ThreadSpokenText.of(markdown, codeSummary)
        if (spoken.isEmpty()) { mutable.value = ThreadReadAloudState(); return }
        mutable.value = ThreadReadAloudState(readingKey = key)
        engine.speak(
            ThreadSpokenText.chunks(spoken), ThreadSpokenText.locale(spoken, ui),
            onEnd = { if (mine == turn) mutable.value = ThreadReadAloudState() },
            onError = { if (mine == turn) mutable.value = ThreadReadAloudState(failedKey = key) },
        )
    }

    fun stop() {
        turn += 1
        engine.stop()
        mutable.value = ThreadReadAloudState()
    }

    /** Leaving the thread ends its reading and frees the engine. Another thread's reading goes on. */
    fun leave(screen: Any) {
        if (reader != null && reader !== screen) return
        stop()
        reader = null
        engine.release()
    }

    fun failureShown() { mutable.value = mutable.value.copy(failedKey = null) }

    companion object {
        private var shared: ThreadReadAloud? = null

        /** One for the app, so that a reading goes on when the screen is only built anew. */
        fun of(context: Context): ThreadReadAloud =
            shared ?: ThreadReadAloud(AndroidThreadSpeechEngine(context.applicationContext)).also { shared = it }
    }
}

/** The system's TextToSpeech. Other sound gets quieter meanwhile, and a call or another player ends the reading. */
internal class AndroidThreadSpeechEngine(private val context: Context) : ThreadSpeechEngine {
    private class Job(val chunks: List<String>, val locale: Locale, val onEnd: () -> Unit, val onError: () -> Unit)

    private val main = Handler(Looper.getMainLooper())
    private val audio = context.getSystemService(Context.AUDIO_SERVICE) as? AudioManager
    private val focusListener = AudioManager.OnAudioFocusChangeListener { change ->
        if (change == AudioManager.AUDIOFOCUS_LOSS || change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) finish { it.onEnd() }
    }
    private var tts: TextToSpeech? = null
    private var isReady = false
    private var job: Job? = null
    private var serial = 0

    override fun speak(chunks: List<String>, locale: Locale, onEnd: () -> Unit, onError: () -> Unit) {
        job = Job(chunks, locale, onEnd, onError)
        serial += 1
        if (tts != null) { if (isReady) begin(); return }
        // Without an engine the constructor reports the failure before it returns, so the answer is always taken up later.
        lateinit var started: TextToSpeech
        started = TextToSpeech(context) { status -> main.post { if (tts === started) onStarted(status) } }
        tts = started
    }

    private fun onStarted(status: Int) {
        val engine = tts ?: return
        if (status != TextToSpeech.SUCCESS) {
            release { it.onError() }
            return
        }
        isReady = true
        engine.setAudioAttributes(
            AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build(),
        )
        engine.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
            override fun onStart(utteranceId: String?) = Unit
            override fun onDone(utteranceId: String?) = report(utteranceId) { id, last -> if (id == last) finish { it.onEnd() } }
            @Suppress("OVERRIDE_DEPRECATION") // The only one Android always calls.
            override fun onError(utteranceId: String?) = report(utteranceId) { _, _ -> finish { it.onError() } }
        })
        if (job != null) begin()
    }

    /** Runs [then] on the main thread with the finished piece and the last one, if [utteranceId] is of the current message. */
    private fun report(utteranceId: String?, then: (Int, Int) -> Unit) {
        main.post {
            val (message, piece) = utteranceId?.split(':')?.mapNotNull(String::toIntOrNull)?.takeIf { it.size == 2 } ?: return@post
            val current = job
            if (current != null && message == serial) then(piece, current.chunks.lastIndex)
        }
    }

    private fun begin() {
        val engine = tts ?: return
        val now = job ?: return
        val hasVoice = runCatching { engine.setLanguage(now.locale) }.getOrDefault(TextToSpeech.LANG_NOT_SUPPORTED) >= TextToSpeech.LANG_AVAILABLE
        if (!hasVoice || !requestFocus()) return finish { it.onError() }
        now.chunks.forEachIndexed { index, chunk ->
            val mode = if (index == 0) TextToSpeech.QUEUE_FLUSH else TextToSpeech.QUEUE_ADD
            if (engine.speak(chunk, mode, null, "$serial:$index") != TextToSpeech.SUCCESS) return finish { it.onError() }
        }
    }

    @Suppress("DEPRECATION") // The request object needs Android 8, and the app runs from 7.
    private fun requestFocus(): Boolean = audio == null ||
        audio.requestAudioFocus(focusListener, AudioManager.STREAM_MUSIC, AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_MAY_DUCK) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED

    private fun finish(tell: (Job) -> Unit) {
        val ended = job ?: return
        stop()
        tell(ended)
    }

    override fun stop() {
        if (job == null) return
        job = null
        if (isReady) tts?.stop()
        @Suppress("DEPRECATION")
        audio?.abandonAudioFocus(focusListener)
    }

    override fun release() = release {}

    private fun release(tell: (Job) -> Unit) {
        finish(tell)
        tts?.shutdown()
        tts = null
        isReady = false
    }
}
