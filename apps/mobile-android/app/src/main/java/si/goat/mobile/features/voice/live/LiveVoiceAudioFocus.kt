package si.goat.mobile.features.voice.live

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.Build

interface LiveVoiceAudioFocusController {
    fun requestFocus(
        onFocusLost: (permanent: Boolean) -> Unit,
        onFocusGained: () -> Unit = {},
    ): Boolean
    fun abandonFocus()
}

internal class AndroidAudioFocusController(
    private val context: Context,
) : LiveVoiceAudioFocusController {
    private val lock = Any()
    private var activeFocusRequest: AudioFocusRequest? = null
    private var legacyListener: AudioManager.OnAudioFocusChangeListener? = null

    private fun audioManager(): AudioManager? =
        runCatching { context.getSystemService(Context.AUDIO_SERVICE) as? AudioManager }.getOrNull()

    override fun requestFocus(
        onFocusLost: (permanent: Boolean) -> Unit,
        onFocusGained: () -> Unit,
    ): Boolean {
        val manager = audioManager() ?: return false
        val listener = AudioManager.OnAudioFocusChangeListener { change ->
            when (change) {
                AudioManager.AUDIOFOCUS_LOSS -> onFocusLost(true)
                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT,
                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> onFocusLost(false)
                AudioManager.AUDIOFOCUS_GAIN -> onFocusGained()
            }
        }
        synchronized(lock) {
            abandonFocusLocked(manager)
            return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                val req = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_EXCLUSIVE)
                    .setAudioAttributes(
                        AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                            .build(),
                    )
                    .setOnAudioFocusChangeListener(listener)
                    .build()
                val res = runCatching { manager.requestAudioFocus(req) }.getOrDefault(AudioManager.AUDIOFOCUS_REQUEST_FAILED)
                if (res == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
                    activeFocusRequest = req
                    true
                } else {
                    false
                }
            } else {
                @Suppress("DEPRECATION")
                val res = runCatching {
                    manager.requestAudioFocus(
                        listener,
                        AudioManager.STREAM_VOICE_CALL,
                        AudioManager.AUDIOFOCUS_GAIN_TRANSIENT,
                    )
                }.getOrDefault(AudioManager.AUDIOFOCUS_REQUEST_FAILED)
                if (res == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
                    legacyListener = listener
                    true
                } else {
                    false
                }
            }
        }
    }

    override fun abandonFocus() {
        val manager = audioManager() ?: return
        synchronized(lock) {
            abandonFocusLocked(manager)
        }
    }

    private fun abandonFocusLocked(manager: AudioManager) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            activeFocusRequest?.let { req -> runCatching { manager.abandonAudioFocusRequest(req) } }
            activeFocusRequest = null
        } else {
            legacyListener?.let { listener ->
                @Suppress("DEPRECATION")
                runCatching { manager.abandonAudioFocus(listener) }
            }
            legacyListener = null
        }
    }
}
