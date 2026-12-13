package expo.modules.goatnativecontrols

import android.Manifest
import android.content.pm.PackageManager
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Handler
import android.os.Looper
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import android.util.Base64
import expo.modules.kotlin.Promise
import expo.modules.kotlin.functions.Queues
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import java.util.Locale
import kotlin.concurrent.thread
import kotlin.math.sqrt

class GoatLiveAudioModule : Module() {
  private val main = Handler(Looper.getMainLooper())
  private var owner: String? = null
  @Volatile private var capture: AudioRecord? = null
  private var synth: TextToSpeech? = null
  private var completion: Promise? = null

  override fun definition() = ModuleDefinition {
    Name("GoatLiveAudio")
    Events("onLiveAudio")
    AsyncFunction("capture") { id: String ->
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
          main.post {
            if (capture === recorder) {
              capture = null
              sendEvent("onLiveAudio", mapOf("id" to id, "failed" to true))
            }
          }
        }
      }
      Unit
    }.runOnQueue(Queues.MAIN)
    AsyncFunction("speak") { id: String, text: String, locale: String, promise: Promise ->
      close()
      val context = requireNotNull(appContext.reactContext)
      owner = id
      completion = promise
      synth = TextToSpeech(context) { status ->
        main.post {
          val engine = synth
          if (owner != id || completion !== promise || engine == null) return@post
          if (status != TextToSpeech.SUCCESS) {
            finish(id, false)
            return@post
          }
          engine.language = Locale.forLanguageTag(locale)
          engine.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
            override fun onStart(key: String) = Unit
            override fun onDone(key: String) { main.post { finish(key, true) } }
            @Deprecated("Required by Android")
            override fun onError(key: String) { main.post { finish(key, false) } }
          })
          if (engine.speak(text.take(TextToSpeech.getMaxSpeechInputLength()),
              TextToSpeech.QUEUE_FLUSH, null, id) == TextToSpeech.ERROR) finish(id, false)
        }
      }
    }.runOnQueue(Queues.MAIN)
    AsyncFunction("stop") { id: String -> if (owner == id) close() }.runOnQueue(Queues.MAIN)
    OnActivityEntersBackground { main.post { close() } }
    OnDestroy { main.post { close() } }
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
