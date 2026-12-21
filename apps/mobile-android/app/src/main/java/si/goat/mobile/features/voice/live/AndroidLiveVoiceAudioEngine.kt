package si.goat.mobile.features.voice.live

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import android.os.Build
import androidx.core.content.ContextCompat
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.sqrt
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import si.goat.mobile.features.voice.VoiceAudioPermissionHost

internal const val LIVE_VOICE_DEFAULT_CAPTURE_SAMPLE_RATE_HZ = 16_000
internal const val LIVE_VOICE_DEFAULT_PLAYBACK_SAMPLE_RATE_HZ = 24_000
private const val LIVE_VOICE_FRAME_MS = 20
private const val LIVE_VOICE_PLAYBACK_QUEUE_CAPACITY = 32

/** Computes normalized `[0f..1f]` RMS energy level for little-endian signed 16-bit PCM samples. */
internal fun computePcm16RmsLevel(pcm16Bytes: ByteArray, length: Int = pcm16Bytes.size): Float {
    val usable = (length.coerceAtMost(pcm16Bytes.size)) and Int.MAX_VALUE.xor(1)
    if (usable < 2) return 0f
    val sampleCount = usable / 2
    var sumSquares = 0.0
    var i = 0
    while (i < usable) {
        val lo = pcm16Bytes[i].toInt() and 0xFF
        val hi = pcm16Bytes[i + 1].toInt() shl 8
        val sample = (hi or lo).toShort().toDouble() / 32768.0
        sumSquares += sample * sample
        i += 2
    }
    val rms = sqrt(sumSquares / sampleCount)
    // Scale speech RMS (~0.02..0.25) smoothly into [0..1] for responsive level meters.
    return (rms * 4.0).toFloat().coerceIn(0f, 1f)
}

interface LiveVoicePermissionChecker {
    suspend fun requestRecordAudioPermission(): Boolean
}

interface LiveVoiceEchoCancelerHandle {
    fun release()
}

interface LiveVoiceCaptureHardware {
    val audioSessionId: Int
    fun startRecording()
    fun readPcm16(buffer: ByteArray, offset: Int, length: Int): Int
    fun stopAndRelease()
}

interface LiveVoicePlaybackHardware {
    val sampleRateHz: Int
    fun play()
    fun writePcm16(pcm16Bytes: ByteArray): Int
    fun pauseAndFlush()
    fun stopAndRelease()
}

interface LiveVoiceAudioFocusController {
    fun requestFocus(onFocusLost: () -> Unit): Boolean
    fun abandonFocus()
}

internal class AndroidLiveVoicePermissionChecker(
    private val context: Context,
) : LiveVoicePermissionChecker {
    override suspend fun requestRecordAudioPermission(): Boolean {
        val alreadyGranted = runCatching {
            ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) ==
                PackageManager.PERMISSION_GRANTED
        }.getOrDefault(false)
        if (alreadyGranted) return true
        return runCatching { VoiceAudioPermissionHost.requestPermission().granted }.getOrDefault(false)
    }
}

private class AndroidAudioRecordCaptureHardware(
    private val audioRecord: AudioRecord,
) : LiveVoiceCaptureHardware {
    override val audioSessionId: Int
        get() = audioRecord.audioSessionId

    override fun startRecording() {
        audioRecord.startRecording()
    }

    override fun readPcm16(buffer: ByteArray, offset: Int, length: Int): Int =
        audioRecord.read(buffer, offset, length)

    override fun stopAndRelease() {
        runCatching {
            if (audioRecord.recordingState == AudioRecord.RECORDSTATE_RECORDING) {
                audioRecord.stop()
            }
        }
        runCatching { audioRecord.release() }
    }

    companion object {
        fun open(sampleRateHz: Int): LiveVoiceCaptureHardware? {
            val minBuf = runCatching {
                AudioRecord.getMinBufferSize(
                    sampleRateHz,
                    AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_16BIT,
                )
            }.getOrDefault(-1)
            if (minBuf <= 0) return null
            val frameBytes = (sampleRateHz * LIVE_VOICE_FRAME_MS / 1000) * 2
            val bufferBytes = maxOf(minBuf * 2, frameBytes * 4)
            val sources = intArrayOf(
                MediaRecorder.AudioSource.VOICE_COMMUNICATION,
                MediaRecorder.AudioSource.MIC,
            )
            for (source in sources) {
                val record = try {
                    @Suppress("MissingPermission")
                    AudioRecord(
                        source,
                        sampleRateHz,
                        AudioFormat.CHANNEL_IN_MONO,
                        AudioFormat.ENCODING_PCM_16BIT,
                        bufferBytes,
                    )
                } catch (_: SecurityException) {
                    return null
                } catch (_: Throwable) {
                    null
                } ?: continue
                if (record.state == AudioRecord.STATE_INITIALIZED) {
                    return AndroidAudioRecordCaptureHardware(record)
                }
                runCatching { record.release() }
            }
            return null
        }
    }
}

private class AndroidAecHandle(
    private val aec: AcousticEchoCanceler,
) : LiveVoiceEchoCancelerHandle {
    override fun release() {
        runCatching { aec.enabled = false }
        runCatching { aec.release() }
    }

    companion object {
        fun attachIfAvailable(audioSessionId: Int): LiveVoiceEchoCancelerHandle? {
            if (audioSessionId <= 0) return null
            val available = runCatching { AcousticEchoCanceler.isAvailable() }.getOrDefault(false)
            if (!available) return null
            val created = runCatching {
                AcousticEchoCanceler.create(audioSessionId)?.apply { enabled = true }
            }.getOrNull() ?: return null
            return AndroidAecHandle(created)
        }
    }
}

private class AndroidAudioTrackPlaybackHardware(
    override val sampleRateHz: Int,
    private val audioTrack: AudioTrack,
) : LiveVoicePlaybackHardware {
    override fun play() {
        if (audioTrack.playState != AudioTrack.PLAYSTATE_PLAYING) {
            audioTrack.play()
        }
    }

    override fun writePcm16(pcm16Bytes: ByteArray): Int {
        if (audioTrack.playState != AudioTrack.PLAYSTATE_PLAYING) {
            audioTrack.play()
        }
        return audioTrack.write(pcm16Bytes, 0, pcm16Bytes.size, AudioTrack.WRITE_BLOCKING)
    }

    override fun pauseAndFlush() {
        runCatching {
            if (audioTrack.playState == AudioTrack.PLAYSTATE_PLAYING) {
                audioTrack.pause()
            }
            audioTrack.flush()
            audioTrack.stop()
        }
    }

    override fun stopAndRelease() {
        pauseAndFlush()
        runCatching { audioTrack.release() }
    }

    companion object {
        fun open(sampleRateHz: Int): LiveVoicePlaybackHardware? {
            val minBuf = runCatching {
                AudioTrack.getMinBufferSize(
                    sampleRateHz,
                    AudioFormat.CHANNEL_OUT_MONO,
                    AudioFormat.ENCODING_PCM_16BIT,
                )
            }.getOrDefault(-1)
            if (minBuf <= 0) return null
            val bufferBytes = maxOf(minBuf * 2, (sampleRateHz / 10) * 2)
            val attrs = AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                .build()
            val format = AudioFormat.Builder()
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setSampleRate(sampleRateHz)
                .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                .build()
            val track = runCatching {
                AudioTrack.Builder()
                    .setAudioAttributes(attrs)
                    .setAudioFormat(format)
                    .setTransferMode(AudioTrack.MODE_STREAM)
                    .setBufferSizeInBytes(bufferBytes)
                    .build()
            }.getOrNull() ?: return null
            if (track.state != AudioTrack.STATE_INITIALIZED) {
                runCatching { track.release() }
                return null
            }
            return AndroidAudioTrackPlaybackHardware(sampleRateHz, track)
        }
    }
}

private class AndroidAudioFocusController(
    private val context: Context,
) : LiveVoiceAudioFocusController {
    private val lock = Any()
    private var activeFocusRequest: AudioFocusRequest? = null
    private var legacyListener: AudioManager.OnAudioFocusChangeListener? = null

    private fun audioManager(): AudioManager? =
        runCatching { context.getSystemService(Context.AUDIO_SERVICE) as? AudioManager }.getOrNull()

    override fun requestFocus(onFocusLost: () -> Unit): Boolean {
        val manager = audioManager() ?: return false
        val listener = AudioManager.OnAudioFocusChangeListener { change ->
            if (change == AudioManager.AUDIOFOCUS_LOSS ||
                change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT
            ) {
                onFocusLost()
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
            activeFocusRequest?.let { req ->
                runCatching { manager.abandonAudioFocusRequest(req) }
            }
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

private data class QueuedPcmChunk(
    val epoch: Long,
    val bytes: ByteArray,
)

/**
 * Production Android full-duplex [LiveVoiceAudioBridge] backed by `AudioRecord` (16 kHz mono
 * PCM16 + `AcousticEchoCanceler` when available) and `AudioTrack` (downlink PCM16 playback with
 * `AudioManager` focus and zero-latency barge-in flush/stop), running strictly off the main thread.
 */
class AndroidLiveVoiceAudioEngine(
    private val permissionChecker: LiveVoicePermissionChecker,
    private val captureFactory: (sampleRateHz: Int) -> LiveVoiceCaptureHardware? = AndroidAudioRecordCaptureHardware::open,
    private val echoCancelerFactory: (audioSessionId: Int) -> LiveVoiceEchoCancelerHandle? = AndroidAecHandle::attachIfAvailable,
    private val playbackFactory: (sampleRateHz: Int) -> LiveVoicePlaybackHardware? = AndroidAudioTrackPlaybackHardware::open,
    private val audioFocus: LiveVoiceAudioFocusController,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) : LiveVoiceAudioBridge {

    constructor(
        context: Context,
        ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    ) : this(
        permissionChecker = AndroidLiveVoicePermissionChecker(context.applicationContext),
        audioFocus = AndroidAudioFocusController(context.applicationContext),
        ioDispatcher = ioDispatcher,
    )

    private val lock = Any()
    private val muted = AtomicBoolean(false)
    private val capturing = AtomicBoolean(false)
    private val playbackEpoch = AtomicLong(0L)
    private var engineScope: CoroutineScope = CoroutineScope(SupervisorJob() + ioDispatcher)
    private var captureJob: Job? = null
    private var captureHardware: LiveVoiceCaptureHardware? = null
    private var aecHandle: LiveVoiceEchoCancelerHandle? = null

    private var playbackSampleRateHz: Int = LIVE_VOICE_DEFAULT_PLAYBACK_SAMPLE_RATE_HZ
    private var playbackHardware: LiveVoicePlaybackHardware? = null
    private var playbackChannel: Channel<QueuedPcmChunk>? = null
    private var playbackJob: Job? = null
    private var focusHeld: Boolean = false

    override suspend fun requestCapturePermission(): Boolean =
        permissionChecker.requestRecordAudioPermission()

    override fun startCapture(sampleRateHz: Int, onPcmChunk: (ByteArray, Float) -> Unit): Boolean {
        val targetRate = sampleRateHz.takeIf { it in 8_000..48_000 } ?: LIVE_VOICE_DEFAULT_CAPTURE_SAMPLE_RATE_HZ
        synchronized(lock) {
            stopCaptureLocked()
            val hw = captureFactory(targetRate) ?: return false
            val aec = runCatching { echoCancelerFactory(hw.audioSessionId) }.getOrNull()
            try {
                hw.startRecording()
            } catch (_: Throwable) {
                runCatching { aec?.release() }
                runCatching { hw.stopAndRelease() }
                return false
            }
            if (!focusHeld) {
                focusHeld = audioFocus.requestFocus { cutPlayback() }
            }
            captureHardware = hw
            aecHandle = aec
            capturing.set(true)
            val chunkBytes = ((targetRate * LIVE_VOICE_FRAME_MS) / 1000 * 2)
                .coerceIn(320, LIVE_V2_PCM_CHUNK_MAX_BYTES)
                .let { it and Int.MAX_VALUE.xor(1) }
            val scope = ensureScopeLocked()
            captureJob = scope.launch {
                val readBuf = ByteArray(chunkBytes)
                try {
                    while (capturing.get()) {
                        val read = hw.readPcm16(readBuf, 0, readBuf.size)
                        if (read > 0) {
                            val evenRead = read and Int.MAX_VALUE.xor(1)
                            if (evenRead <= 0) continue
                            if (muted.get()) continue
                            val copy = readBuf.copyOf(evenRead)
                            val level = computePcm16RmsLevel(copy, evenRead)
                            onPcmChunk(copy, level)
                        } else if (read < 0) {
                            break
                        }
                    }
                } catch (_: CancellationException) {
                    // Normal stop/release cancellation.
                } catch (_: Throwable) {
                    // Hardware closed during teardown.
                } finally {
                    capturing.set(false)
                }
            }
            return true
        }
    }

    override fun setCaptureMuted(muted: Boolean) {
        this.muted.set(muted)
    }

    override fun stopCapture() {
        synchronized(lock) {
            stopCaptureLocked()
        }
    }

    override fun configurePlayback(sampleRateHz: Int) {
        val targetRate = sampleRateHz.takeIf { it in 8_000..48_000 } ?: LIVE_VOICE_DEFAULT_PLAYBACK_SAMPLE_RATE_HZ
        synchronized(lock) {
            if (playbackSampleRateHz == targetRate && playbackHardware != null) return
            playbackSampleRateHz = targetRate
            stopPlaybackLocked()
        }
    }

    override fun playAudioChunk(pcm16Bytes: ByteArray) {
        if (pcm16Bytes.isEmpty() || pcm16Bytes.size % 2 != 0) return
        val epoch = playbackEpoch.get()
        val copy = pcm16Bytes.copyOf()
        val channel = synchronized(lock) {
            ensurePlaybackWorkerLocked()
        } ?: return
        channel.trySend(QueuedPcmChunk(epoch, copy))
    }

    override fun cutPlayback() {
        val hwToFlush: LiveVoicePlaybackHardware?
        val channelToDrain: Channel<QueuedPcmChunk>?
        synchronized(lock) {
            playbackEpoch.incrementAndGet()
            hwToFlush = playbackHardware
            channelToDrain = playbackChannel
        }
        if (channelToDrain != null) {
            while (channelToDrain.tryReceive().isSuccess) {
                // Drain stale pre-barge-in audio buffers immediately.
            }
        }
        hwToFlush?.pauseAndFlush()
    }

    override fun releaseAll() {
        val prevScope: CoroutineScope
        synchronized(lock) {
            playbackEpoch.incrementAndGet()
            stopCaptureLocked()
            stopPlaybackLocked()
            if (focusHeld) {
                audioFocus.abandonFocus()
                focusHeld = false
            }
            prevScope = engineScope
            engineScope = CoroutineScope(SupervisorJob() + ioDispatcher)
        }
        prevScope.cancel()
    }

    private fun ensureScopeLocked(): CoroutineScope = engineScope

    private fun ensurePlaybackWorkerLocked(): Channel<QueuedPcmChunk>? {
        playbackChannel?.let { existing ->
            if (playbackJob?.isActive == true && playbackHardware != null) return existing
        }
        val hw = playbackHardware ?: playbackFactory(playbackSampleRateHz) ?: return null
        if (!focusHeld) {
            focusHeld = audioFocus.requestFocus { cutPlayback() }
        }
        playbackHardware = hw
        val channel = Channel<QueuedPcmChunk>(
            capacity = LIVE_VOICE_PLAYBACK_QUEUE_CAPACITY,
            onBufferOverflow = BufferOverflow.DROP_OLDEST,
        )
        playbackChannel = channel
        val scope = ensureScopeLocked()
        playbackJob = scope.launch {
            try {
                for (item in channel) {
                    if (item.epoch != playbackEpoch.get()) continue
                    hw.play()
                    if (item.epoch != playbackEpoch.get()) continue
                    hw.writePcm16(item.bytes)
                }
            } catch (_: CancellationException) {
                // Normal teardown.
            } catch (_: Throwable) {
                // AudioTrack released mid-write.
            }
        }
        return channel
    }

    private fun stopCaptureLocked() {
        capturing.set(false)
        captureJob?.cancel()
        captureJob = null
        aecHandle?.release()
        aecHandle = null
        captureHardware?.stopAndRelease()
        captureHardware = null
    }

    private fun stopPlaybackLocked() {
        playbackChannel?.close()
        playbackChannel = null
        playbackJob?.cancel()
        playbackJob = null
        playbackHardware?.stopAndRelease()
        playbackHardware = null
    }
}
