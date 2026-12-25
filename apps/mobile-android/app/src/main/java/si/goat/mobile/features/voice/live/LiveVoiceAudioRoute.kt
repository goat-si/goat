package si.goat.mobile.features.voice.live

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.annotation.RequiresApi

/**
 * Platform audio capture/playback seam for full-duplex Live Voice v2.
 * All capture & playback resources MUST be released on [releaseAll].
 */
interface LiveVoiceAudioBridge {
    suspend fun requestCapturePermission(): Boolean = true
    fun startCapture(sampleRateHz: Int, onPcmChunk: (ByteArray, Float) -> Unit): Boolean
    suspend fun startCaptureSuspended(sampleRateHz: Int, onPcmChunk: (ByteArray, Float) -> Unit): Boolean =
        startCapture(sampleRateHz, onPcmChunk)

    /**
     * Puts the phone in call mode without a recorder of its own, for a call whose sound the WebView carries. There is always
     * one owner of the microphone.
     */
    suspend fun startCallAudio() = Unit

    /** Sets the output of that call again, because the WebView picks one too. It never asks for the audio. */
    suspend fun routeCallAudio() = Unit
    fun setCaptureMuted(muted: Boolean)

    /** Asks for the audio that another app took. A muted call wants it too, because its replies are heard. */
    fun reclaimAudio() = Unit
    fun stopCapture()
    fun configurePlayback(sampleRateHz: Int) = Unit
    suspend fun configurePlaybackSuspended(sampleRateHz: Int) = configurePlayback(sampleRateHz)
    fun playAudioChunk(pcm16Bytes: ByteArray)
    fun cutPlayback()

    /** Follows the speaker, earpiece and headset. The calls may come from any thread. */
    fun setRouteListener(listener: LiveVoiceAudioRouteListener) = Unit

    /** True plays through the loudspeaker, false through the headset or, without one, the earpiece. */
    fun setSpeakerOn(on: Boolean) = Unit
    fun releaseAll()
}

enum class LiveVoiceAudioOutput { SPEAKER, EARPIECE, HEADSET }

/** Where replies play, and the private output the person can switch to. A tablet without a headset has none. */
data class LiveVoiceAudioRoute(val output: LiveVoiceAudioOutput, val privateOutput: LiveVoiceAudioOutput?)

interface LiveVoiceAudioRouteListener {
    fun onRouteChanged(route: LiveVoiceAudioRoute)

    /**
     * The headset was unplugged or lost its connection, so the call must not go on in the open. A tablet has no earpiece
     * to fall back to: [playsAloud] says the next reply would come out of the loudspeaker.
     */
    fun onHeadsetLost(playsAloud: Boolean)

    /** Another app has the audio, a phone call for example, and does not give it back. The microphone was muted. */
    fun onAudioTaken() = Unit

    /** Another app needs the audio for a moment. A call whose sound the WebView carries has to go quiet by itself. */
    fun onAudioPaused(paused: Boolean) = Unit
}

/** Puts the phone in call mode and picks the call's output. */
interface LiveVoiceAudioRouter {
    /** [offMain] takes work that must stay off the main thread. */
    fun start(offMain: (() -> Unit) -> Unit, listener: LiveVoiceAudioRouteListener)
    fun setSpeakerOn(on: Boolean)
    fun stop()
}

/**
 * The loudspeaker is the default, since a call is usually held at arm's length. A connected headset wins over it. When
 * the headset goes away the call moves to the earpiece, so a private conversation never starts playing in the room.
 *
 * Android 12 and later pick one communication device. Older versions have a speakerphone switch and Bluetooth SCO.
 */
class AndroidLiveVoiceAudioRouter(private val context: Context) : LiveVoiceAudioRouter {
    private val manager = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val handler = Handler(Looper.getMainLooper())
    private val lock = Any()
    private var active: Active? = null

    /** The person's own choice in this call. Null follows the default. */
    private var speakerChoice: Boolean? = null
    private var route: LiveVoiceAudioRoute? = null

    override fun start(offMain: (() -> Unit) -> Unit, listener: LiveVoiceAudioRouteListener) = synchronized(lock) {
        if (active == null) {
            synchronized(owners) { owner = this }
            manager.mode = AudioManager.MODE_IN_COMMUNICATION
            route = null
            active = Active(offMain, listener).also(Active::register)
        }
        applyLocked()
    }

    override fun setSpeakerOn(on: Boolean) = synchronized(lock) {
        speakerChoice = on
        if (active != null) applyLocked()
    }

    override fun stop() {
        synchronized(lock) {
            val stopped = active ?: return
            active = null
            stopped.unregister()
            // A call moved to another thread starts before the old one is fully gone. Only the last owner leaves call mode.
            synchronized(owners) {
                if (owner !== this) return
                owner = null
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    manager.clearCommunicationDevice()
                } else {
                    setLegacyRoute(LiveVoiceAudioOutput.EARPIECE, bluetooth = false)
                }
                manager.mode = AudioManager.MODE_NORMAL
            }
        }
    }

    private fun devices(): List<AudioDeviceInfo> =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            manager.availableCommunicationDevices
        } else {
            manager.getDevices(AudioManager.GET_DEVICES_OUTPUTS).toList()
        }

    private fun applyLocked() {
        val devices = devices()
        val headset = devices.firstOrNull { it.type in HEADSET_TYPES }
        val earpiece = devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE }
        val privateOutput = when {
            headset != null -> LiveVoiceAudioOutput.HEADSET
            earpiece != null -> LiveVoiceAudioOutput.EARPIECE
            else -> null
        }
        val wanted = if (privateOutput == null || (speakerChoice ?: (headset == null))) LiveVoiceAudioOutput.SPEAKER else privateOutput
        val output = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val device = when (wanted) {
                LiveVoiceAudioOutput.SPEAKER -> devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }
                LiveVoiceAudioOutput.HEADSET -> headset
                LiveVoiceAudioOutput.EARPIECE -> earpiece
            }
            setCommunicationDevice(device, wanted)
        } else {
            setLegacyRoute(wanted, bluetooth = headset?.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO)
            wanted
        }
        val next = LiveVoiceAudioRoute(output, privateOutput)
        if (next == route) return
        route = next
        active?.listener?.onRouteChanged(next)
    }

    /** Android may refuse a device that is just going away. The screen then shows the output really in use. */
    @RequiresApi(Build.VERSION_CODES.S)
    private fun setCommunicationDevice(device: AudioDeviceInfo?, wanted: LiveVoiceAudioOutput): LiveVoiceAudioOutput {
        if (device != null && runCatching { manager.setCommunicationDevice(device) }.getOrDefault(false)) return wanted
        return when (manager.communicationDevice?.type) {
            null -> wanted
            AudioDeviceInfo.TYPE_BUILTIN_SPEAKER -> LiveVoiceAudioOutput.SPEAKER
            AudioDeviceInfo.TYPE_BUILTIN_EARPIECE -> LiveVoiceAudioOutput.EARPIECE
            else -> LiveVoiceAudioOutput.HEADSET
        }
    }

    @Suppress("DEPRECATION")
    private fun setLegacyRoute(output: LiveVoiceAudioOutput, bluetooth: Boolean) {
        val sco = bluetooth && output == LiveVoiceAudioOutput.HEADSET
        if (sco != manager.isBluetoothScoOn) {
            if (sco) manager.startBluetoothSco() else manager.stopBluetoothSco()
            manager.isBluetoothScoOn = sco
        }
        manager.isSpeakerphoneOn = output == LiveVoiceAudioOutput.SPEAKER
    }

    private inner class Active(
        private val offMain: (() -> Unit) -> Unit,
        val listener: LiveVoiceAudioRouteListener,
    ) : AudioDeviceCallback() {
        private val headsets = devices().filter { it.type in HEADSET_TYPES }.map { it.id }.toMutableSet()

        /** Android sends this just before sound would move from a headset to the loudspeaker. */
        private val becomingNoisy = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                if (intent.action == AudioManager.ACTION_AUDIO_BECOMING_NOISY) whileActive { headsetLostLocked() }
            }
        }

        fun register() {
            // Only the system can send this one, so it needs no export flag.
            context.registerReceiver(becomingNoisy, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY), null, handler)
            manager.registerAudioDeviceCallback(this, handler)
        }

        fun unregister() {
            context.unregisterReceiver(becomingNoisy)
            manager.unregisterAudioDeviceCallback(this)
        }

        // Android calls this once right away with every device that is already there.
        override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>) = whileActive {
            val connected = added.filter { it.type in HEADSET_TYPES && headsets.add(it.id) }
            // A headset put on during the call takes it over, whatever was chosen before.
            if (connected.isNotEmpty()) speakerChoice = null
            applyLocked()
        }

        override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) = whileActive {
            val gone = removed.filter { it.type in HEADSET_TYPES }.onEach { headsets.remove(it.id) }
            if (gone.isNotEmpty() && route?.output == LiveVoiceAudioOutput.HEADSET) headsetLostLocked() else applyLocked()
        }

        private fun headsetLostLocked() {
            listener.onHeadsetLost(playsAloud = devices().none { it.type == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE })
            speakerChoice = false
            applyLocked()
        }

        private fun whileActive(change: () -> Unit) = offMain {
            synchronized(lock) { if (active === this) change() }
        }
    }

    private companion object {
        val owners = Any()
        var owner: AndroidLiveVoiceAudioRouter? = null

        val HEADSET_TYPES = setOf(
            AudioDeviceInfo.TYPE_WIRED_HEADSET,
            AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
            AudioDeviceInfo.TYPE_USB_HEADSET,
            AudioDeviceInfo.TYPE_BLUETOOTH_SCO,
            AudioDeviceInfo.TYPE_BLE_HEADSET,
            AudioDeviceInfo.TYPE_HEARING_AID,
        )
    }
}
