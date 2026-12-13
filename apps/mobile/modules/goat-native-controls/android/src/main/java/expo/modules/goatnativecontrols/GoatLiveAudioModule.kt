package expo.modules.goatnativecontrols

import android.Manifest
import android.content.pm.PackageManager
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import android.util.Base64
import expo.modules.kotlin.Promise
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import java.util.Locale
import java.util.concurrent.Executors
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlin.concurrent.thread
import kotlin.math.sqrt

class GoatLiveAudioModule : Module() {
  // The recorder reader must stay separate so a blocked read never queues ahead of stop.
  private val audioDispatcher = Executors.newSingleThreadExecutor { work ->
    Thread(work, "GoatLiveAudioControl")
  }.asCoroutineDispatcher()
  private val audioScope = CoroutineScope(SupervisorJob() + audioDispatcher)
  private var background = false
  private var owner: String? = null
  @Volatile private var capture: AudioRecord? = null
  private var synth: TextToSpeech? = null
  private var completion: Promise? = null

  override fun definition() = ModuleDefinition {
    Name("GoatLiveAudio")
    Events("onLiveAudio")
    AsyncFunction("capture") { id: String ->
      check(!background) { "Inactive" }
      close()
      val context = requireNotNull(appContext.reactContext)
      check(context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED)
      val channel = AudioFormat.CHANNEL_IN_MONO
      val format = AudioFormat.ENCODING_PCM_16BIT
      val minSize = AudioRecord.getMinBufferSize(16000, channel, format)
      check(minSize > 0)
      val recorder = AudioRecord(MediaRecorder.AudioSource.VOICE_RECOGNITION, 16000, channel,
        format, maxOf(minSize, 8192))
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
              val sample = ((buffer[i].toInt() and 255) or (buffer[i+1].toInt() shl 8)).toDouble()
              sum += sample * sample
            }
            sendEvent("onLiveAudio", mapOf("id" to id,
              "pcm" to Base64.encodeToString(buffer, 0, size, Base64.NO_WRAP),
              "rms" to sqrt(sum / (size / 2)) / 32768))
          }
        } catch (_: IllegalStateException) {
          // A platform interruption can also terminate a blocking read.
        } finally {
          recorder.release()
          audioScope.launch {
            if (capture === recorder) {
              capture = null
              sendEvent("onLiveAudio", mapOf("id" to id, "failed" to true))
            }
          }
        }
      }
      Unit
    }.runOnQueue(audioScope)
    AsyncFunction("speak") { id: String, text: String, locale: String, promise: Promise ->
      check(!background) { "Inactive" }
      close()
      val context = requireNotNull(appContext.reactContext)
      owner = id
      completion = promise
      synth = TextToSpeech(context) { status ->
        audioScope.launch {
          val engine = synth
          if (owner != id || completion !== promise || engine == null) return@launch
          if (status != TextToSpeech.SUCCESS) {
            finish(id, false)
            return@launch
          }
          engine.language = Locale.forLanguageTag(locale)
          engine.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
            override fun onStart(key: String) = Unit
            override fun onDone(key: String) { audioScope.launch { finish(key, true) } }
            @Deprecated("Required by Android")
            override fun onError(key: String) { audioScope.launch { finish(key, false) } }
          })
          if (engine.speak(text.take(TextToSpeech.getMaxSpeechInputLength()),
              TextToSpeech.QUEUE_FLUSH, null, id) == TextToSpeech.ERROR) finish(id, false)
        }
      }
    }.runOnQueue(audioScope)
    AsyncFunction("stop") { id: String -> if (owner == id) close() }.runOnQueue(audioScope)
    OnActivityEntersBackground {
      audioScope.launch {
        background = true
        close()
      }
    }
    OnActivityEntersForeground { audioScope.launch { background = false } }
    OnDestroy {
      audioScope.launch {
        try {
          close()
        } finally {
          audioScope.cancel()
          audioDispatcher.close()
        }
      }
    }
  }

  private fun finish(id: String, ok: Boolean) {
    if (id != owner) return
    val pending = completion
    completion = null
    if (ok) pending?.resolve(null)
    else pending?.reject("ERR_LIVE_AUDIO", "Speech playback unavailable", null)
  }

  private fun close() {
    owner = null
    val recorder = capture
    capture = null
    // The reader releases the recorder when stop unblocks read.
    if (recorder != null && recorder.state == AudioRecord.STATE_INITIALIZED) {
      runCatching { recorder.stop() }
    }
    synth?.stop()
    synth?.shutdown()
    synth = null
    completion?.resolve(null)
    completion = null
  }
}
