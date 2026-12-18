package si.goat.mobile.platform

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import android.util.Base64
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import java.util.Locale
import java.util.concurrent.Executors
import kotlin.concurrent.thread
import kotlin.math.sqrt

interface LiveAudioCompletion {
  fun onComplete()
  fun onError(code: String, message: String)
}

/**
 * Pure Expo-free live audio capture and TextToSpeech controller.
 * Serializes all control/callback transitions on a single dedicated worker thread away from the UI looper.
 */
class GoatLiveAudioController(
  private val onEvent: (Map<String, Any>) -> Unit,
) {
  val audioDispatcher = Executors.newSingleThreadExecutor { work ->
    Thread(work, "GoatLiveAudioControl")
  }.asCoroutineDispatcher()
  val audioScope = CoroutineScope(SupervisorJob() + audioDispatcher)

  private var background = false
  private var owner: String? = null
  @Volatile private var capture: AudioRecord? = null
  private var synth: TextToSpeech? = null
  private var completion: LiveAudioCompletion? = null

  /** Must be called on [audioScope]. */
  fun captureOnQueue(context: Context, id: String) {
    check(!background) { "Inactive" }
    close()
    check(context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED)
    val channel = AudioFormat.CHANNEL_IN_MONO
    val format = AudioFormat.ENCODING_PCM_16BIT
    val minSize = AudioRecord.getMinBufferSize(16000, channel, format)
    check(minSize > 0)
    val recorder = AudioRecord(
      MediaRecorder.AudioSource.VOICE_RECOGNITION,
      16000,
      channel,
      format,
      maxOf(minSize, 8192),
    )
    try {
      recorder.startRecording()
      check(recorder.recordingState == AudioRecord.RECORDSTATE_RECORDING)
    } catch (error: Exception) {
      recorder.release()
      throw error
    }
    owner = id
    capture = recorder
    thread(name = "GoatLiveAudio") {
      val buffer = ByteArray(2048)
      try {
        while (capture === recorder) {
          val size = recorder.read(buffer, 0, buffer.size)
          if (size <= 0 || capture !== recorder) break
          var sum = 0.0
          for (i in 0 until size - 1 step 2) {
            val sample = ((buffer[i].toInt() and 255) or (buffer[i + 1].toInt() shl 8)).toDouble()
            sum += sample * sample
          }
          onEvent(
            mapOf(
              "id" to id,
              "pcm" to Base64.encodeToString(buffer, 0, size, Base64.NO_WRAP),
              "rms" to sqrt(sum / (size / 2)) / 32768,
            ),
          )
        }
      } catch (_: IllegalStateException) {
        // A platform interruption can also terminate a blocking read.
      } finally {
        recorder.release()
        audioScope.launch {
          if (capture === recorder) {
            capture = null
            onEvent(mapOf("id" to id, "failed" to true))
          }
        }
      }
    }
  }

  /** Must be called on [audioScope]. */
  fun speakOnQueue(context: Context, id: String, text: String, locale: String, callback: LiveAudioCompletion) {
    check(!background) { "Inactive" }
    close()
    owner = id
    completion = callback
    synth = TextToSpeech(context) { status ->
      audioScope.launch {
        val engine = synth
        if (owner != id || completion !== callback || engine == null) return@launch
        if (status != TextToSpeech.SUCCESS) {
          finish(id, false)
          return@launch
        }
        engine.language = Locale.forLanguageTag(locale)
        engine.setOnUtteranceProgressListener(
          object : UtteranceProgressListener() {
            override fun onStart(key: String) = Unit
            override fun onDone(key: String) {
              audioScope.launch { finish(key, true) }
            }

            @Deprecated("Required by Android")
            override fun onError(key: String) {
              audioScope.launch { finish(key, false) }
            }
          },
        )
        if (engine.speak(
            text.take(TextToSpeech.getMaxSpeechInputLength()),
            TextToSpeech.QUEUE_FLUSH,
            null,
            id,
          ) == TextToSpeech.ERROR
        ) {
          finish(id, false)
        }
      }
    }
  }

  /** Must be called on [audioScope]. */
  fun stopOnQueue(id: String) {
    if (owner == id) close()
  }

  fun onEnterBackground() {
    audioScope.launch {
      background = true
      close()
    }
  }

  fun onEnterForeground() {
    audioScope.launch {
      background = false
    }
  }

  fun destroy() {
    audioScope.launch {
      try {
        close()
      } finally {
        audioScope.cancel()
        audioDispatcher.close()
      }
    }
  }

  private fun finish(id: String, ok: Boolean) {
    if (id != owner) return
    val pending = completion
    completion = null
    if (ok) pending?.onComplete()
    else pending?.onError("ERR_LIVE_AUDIO", "Speech playback unavailable")
  }

  private fun close() {
    owner = null
    val recorder = capture
    capture = null
    if (recorder != null && recorder.state == AudioRecord.STATE_INITIALIZED) {
      runCatching { recorder.stop() }
    }
    synth?.stop()
    synth?.shutdown()
    synth = null
    completion?.onComplete()
    completion = null
  }
}
