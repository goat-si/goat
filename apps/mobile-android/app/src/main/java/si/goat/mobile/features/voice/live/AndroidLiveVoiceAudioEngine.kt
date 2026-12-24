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
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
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
    /** Stops recording to unblock any in-flight [readPcm16] call without releasing native memory yet. */
    fun stopRecording()
    /** Releases native resources strictly after the capture read loop has exited. */
    fun release()
}

interface LiveVoicePlaybackHardware {
    val sampleRateHz: Int
    fun play()
    /** Writes PCM16 bytes without implicitly calling [play] so barge-in cuts never race. */
    fun writePcm16(pcm16Bytes: ByteArray): Int
    /** Immediately pauses, flushes queued audio, and stops playback to unblock any in-flight write. */
    fun pauseAndFlush()
    /** Releases native resources strictly after the playback write loop has exited. */
    fun release()
}

interface LiveVoiceAudioFocusController {
    fun requestFocus(
        onFocusLost: (permanent: Boolean) -> Unit,
        onFocusGained: () -> Unit = {},
    ): Boolean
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
        return try {
            VoiceAudioPermissionHost.requestPermission().granted
        } catch (c: CancellationException) {
            throw c
        } catch (_: Throwable) {
            false
        }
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

    override fun stopRecording() {
        runCatching {
            if (audioRecord.recordingState == AudioRecord.RECORDSTATE_RECORDING) {
                audioRecord.stop()
            }
        }
    }

    override fun release() {
        stopRecording()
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

    override fun writePcm16(pcm16Bytes: ByteArray): Int =
        audioTrack.write(pcm16Bytes, 0, pcm16Bytes.size, AudioTrack.WRITE_BLOCKING)

    override fun pauseAndFlush() {
        runCatching {
            if (audioTrack.playState == AudioTrack.PLAYSTATE_PLAYING) {
                audioTrack.pause()
            }
            audioTrack.flush()
            audioTrack.stop()
        }
    }

    override fun release() {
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

private data class QueuedPcmChunk(
    val epoch: Long,
    val bytes: ByteArray,
)

/**
 * Production Android full-duplex [LiveVoiceAudioBridge] backed by `AudioRecord` (16 kHz mono
 * PCM16 + `AcousticEchoCanceler` when available) and `AudioTrack` (downlink PCM16 playback with
 * `AudioManager` focus and zero-latency barge-in flush/stop).
 *
 * Concurrency & safety invariants:
 * - All AudioFlinger / AudioManager IPC runs off-main on [ioDispatcher] / serialized control worker.
 * - `play()` and `pauseAndFlush()` are serialized under [playbackControlLock] with monotonic
 *   [playbackEpoch] so cut barge-in audio can never replay after `cutPlayback()`.
 * - Native `release()` on `AudioRecord`, `AcousticEchoCanceler`, and `AudioTrack` runs ONLY inside
 *   each worker coroutine's `finally` block after blocking JNI `read()`/`write()` has unwound.
 * - Audio focus loss suppresses playback (and capture on permanent loss) until focus is re-acquired.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class AndroidLiveVoiceAudioEngine(
    private val permissionChecker: LiveVoicePermissionChecker,
    private val captureFactory: (sampleRateHz: Int) -> LiveVoiceCaptureHardware? = AndroidAudioRecordCaptureHardware::open,
    private val echoCancelerFactory: (audioSessionId: Int) -> LiveVoiceEchoCancelerHandle? = AndroidAecHandle::attachIfAvailable,
    private val playbackFactory: (sampleRateHz: Int) -> LiveVoicePlaybackHardware? = AndroidAudioTrackPlaybackHardware::open,
    private val audioFocus: LiveVoiceAudioFocusController,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val audioRouter: LiveVoiceAudioRouter? = null,
) : LiveVoiceAudioBridge {

    constructor(
        context: Context,
        ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    ) : this(
        permissionChecker = AndroidLiveVoicePermissionChecker(context.applicationContext),
        audioFocus = AndroidAudioFocusController(context.applicationContext),
        ioDispatcher = ioDispatcher,
        audioRouter = AndroidLiveVoiceAudioRouter(context.applicationContext),
    )

    private val lock = Any()
    private val playbackControlLock = Any()
    private val muted = AtomicBoolean(false)
    private val capturing = AtomicBoolean(false)
    private val focusSuppressed = AtomicBoolean(false)

    /** The WebView has the microphone and the sound. This engine only holds the audio focus and the output. */
    private val hasOutsideMedia = AtomicBoolean(false)
    private val playbackEpoch = AtomicLong(0L)
    private val controlDispatcher = ioDispatcher.limitedParallelism(1)
    private val controlScope = CoroutineScope(SupervisorJob() + controlDispatcher)
    private var workerScope: CoroutineScope = CoroutineScope(SupervisorJob() + ioDispatcher)

    private var captureJob: Job? = null
    private var captureHardware: LiveVoiceCaptureHardware? = null
    private var aecHandle: LiveVoiceEchoCancelerHandle? = null

    private var playbackSampleRateHz: Int = LIVE_VOICE_DEFAULT_PLAYBACK_SAMPLE_RATE_HZ
    private var playbackHardware: LiveVoicePlaybackHardware? = null
    private var playbackChannel: Channel<QueuedPcmChunk>? = null
    private var playbackJob: Job? = null
    private var focusHeld: Boolean = false

    @Volatile
    private var routeListener: LiveVoiceAudioRouteListener? = null

    override fun setRouteListener(listener: LiveVoiceAudioRouteListener) {
        routeListener = listener
    }

    override fun setSpeakerOn(on: Boolean) {
        controlScope.launch { audioRouter?.setSpeakerOn(on) }
    }

    override suspend fun requestCapturePermission(): Boolean =
        permissionChecker.requestRecordAudioPermission()

    override suspend fun startCaptureSuspended(
        sampleRateHz: Int,
        onPcmChunk: (ByteArray, Float) -> Unit,
    ): Boolean = withContext(controlDispatcher) {
        startCaptureInternal(sampleRateHz, onPcmChunk)
    }

    override suspend fun configurePlaybackSuspended(sampleRateHz: Int) {
        withContext(controlDispatcher) {
            configurePlaybackInternal(sampleRateHz)
        }
    }

    override suspend fun startCallAudio() = withContext(controlDispatcher) {
        val isRefused = synchronized(lock) {
            stopCaptureLocked()
            hasOutsideMedia.set(true)
            startRouteLocked()
            if (!focusHeld) {
                focusHeld = requestAudioFocusLocked()
                focusSuppressed.set(!focusHeld)
            }
            !focusHeld
        }
        if (isRefused) reportAudioTaken()
        reportAudioPause()
    }

    private fun startRouteLocked() {
        routeListener?.let { listener -> audioRouter?.start({ work -> controlScope.launch { work() } }, listener) }
    }

    override fun startCapture(sampleRateHz: Int, onPcmChunk: (ByteArray, Float) -> Unit): Boolean =
        startCaptureInternal(sampleRateHz, onPcmChunk)

    private fun startCaptureInternal(sampleRateHz: Int, onPcmChunk: (ByteArray, Float) -> Unit): Boolean {
        val targetRate = sampleRateHz.takeIf { it in 8_000..48_000 } ?: LIVE_VOICE_DEFAULT_CAPTURE_SAMPLE_RATE_HZ
        synchronized(lock) {
            stopCaptureLocked()
            // Call mode comes first: the recorder and the player take their device from it.
            startRouteLocked()
            hasOutsideMedia.set(false)
            val hw = captureFactory(targetRate) ?: return false
            val aec = runCatching { echoCancelerFactory(hw.audioSessionId) }.getOrNull()
            try {
                hw.startRecording()
            } catch (_: Throwable) {
                runCatching { aec?.release() }
                runCatching { hw.release() }
                return false
            }
            if (!focusHeld) {
                val granted = requestAudioFocusLocked()
                focusHeld = granted
                if (granted) focusSuppressed.set(false)
            } else {
                focusSuppressed.set(false)
            }
            captureHardware = hw
            aecHandle = aec
            capturing.set(true)
            val chunkBytes = ((targetRate * LIVE_VOICE_FRAME_MS) / 1000 * 2)
                .coerceIn(320, LIVE_V2_PCM_CHUNK_MAX_BYTES)
                .let { it and Int.MAX_VALUE.xor(1) }
            val scope = workerScope
            val captureReleased = AtomicBoolean(false)
            val releaseCapture: () -> Unit = {
                if (captureReleased.compareAndSet(false, true)) {
                    runCatching { aec?.release() }
                    runCatching { hw.release() }
                    synchronized(lock) {
                        if (captureHardware === hw) captureHardware = null
                        if (aecHandle === aec) aecHandle = null
                    }
                }
            }
            val job = scope.launch {
                val readBuf = ByteArray(chunkBytes)
                try {
                    while (capturing.get()) {
                        val read = hw.readPcm16(readBuf, 0, readBuf.size)
                        if (read > 0) {
                            val evenRead = read and Int.MAX_VALUE.xor(1)
                            if (evenRead <= 0) continue
                            if (muted.get() || focusSuppressed.get()) continue
                            val copy = readBuf.copyOf(evenRead)
                            val level = computePcm16RmsLevel(copy, evenRead)
                            onPcmChunk(copy, level)
                        } else if (read < 0) {
                            break
                        }
                    }
                } catch (_: CancellationException) {
                    // Normal teardown cancellation.
                } catch (_: Throwable) {
                    // Hardware closed during teardown.
                } finally {
                    capturing.set(false)
                    releaseCapture()
                }
            }
            job.invokeOnCompletion { releaseCapture() }
            captureJob = job
            return true
        }
    }

    override fun setCaptureMuted(muted: Boolean) {
        this.muted.set(muted)
        if (muted || !focusSuppressed.get()) return
        // After another app took the audio for good, Android never gives it back by itself.
        controlScope.launch {
            val isRefused = synchronized(lock) {
                if (focusHeld || !(capturing.get() || hasOutsideMedia.get())) return@launch
                focusHeld = requestAudioFocusLocked()
                if (focusHeld) onFocusBack()
                !focusHeld
            }
            if (isRefused) reportAudioTaken()
        }
    }

    override fun stopCapture() {
        controlScope.launch {
            synchronized(lock) { stopCaptureLocked() }
        }
    }

    override fun configurePlayback(sampleRateHz: Int) {
        controlScope.launch {
            configurePlaybackInternal(sampleRateHz)
        }
    }

    private fun configurePlaybackInternal(sampleRateHz: Int) {
        val targetRate = sampleRateHz.takeIf { it in 8_000..48_000 } ?: LIVE_VOICE_DEFAULT_PLAYBACK_SAMPLE_RATE_HZ
        val detached = synchronized(lock) {
            if (playbackSampleRateHz == targetRate && playbackHardware != null) return
            playbackSampleRateHz = targetRate
            detachPlaybackLocked()
        }
        finishStopPlayback(detached)
    }

    override fun playAudioChunk(pcm16Bytes: ByteArray) {
        if (pcm16Bytes.isEmpty() || pcm16Bytes.size % 2 != 0) return
        if (focusSuppressed.get()) return
        val epoch = playbackEpoch.get()
        val copy = pcm16Bytes.copyOf()
        val existing = synchronized(lock) {
            if (playbackJob?.isActive == true && playbackHardware != null) playbackChannel else null
        }
        if (existing != null) {
            existing.trySend(QueuedPcmChunk(epoch, copy))
            return
        }
        // Lazy AudioTrack + AudioFocus initialization runs strictly off-main on controlScope.
        controlScope.launch {
            if (focusSuppressed.get() || epoch != playbackEpoch.get()) return@launch
            val (ch, hasFocus) = synchronized(lock) { ensurePlaybackWorkerLocked() to focusHeld }
            if (ch == null) {
                if (!hasFocus && focusSuppressed.get()) reportAudioTaken()
                return@launch
            }
            if (epoch == playbackEpoch.get() && !focusSuppressed.get()) {
                ch.trySend(QueuedPcmChunk(epoch, copy))
            }
        }
    }

    override fun cutPlayback() {
        val channelToDrain = synchronized(lock) { playbackChannel }
        synchronized(playbackControlLock) {
            playbackEpoch.incrementAndGet()
        }
        if (channelToDrain != null) {
            while (channelToDrain.tryReceive().isSuccess) {
                // Drain pre-barge-in audio immediately.
            }
        }
        controlScope.launch {
            flushPlaybackHardware()
        }
    }

    /** Executes serialized pause+flush immediately without nesting [lock] and [playbackControlLock]. */
    internal fun flushPlaybackHardware() {
        val hw = synchronized(lock) { playbackHardware }
        synchronized(playbackControlLock) {
            hw?.pauseAndFlush()
        }
    }

    override fun releaseAll() {
        playbackEpoch.incrementAndGet()
        capturing.set(false)
        controlScope.launch {
            val (prevScope, detachedPlayback) = synchronized(lock) {
                stopCaptureLocked()
                val pb = detachPlaybackLocked()
                if (focusHeld) {
                    audioFocus.abandonFocus()
                    focusHeld = false
                }
                focusSuppressed.set(false)
                hasOutsideMedia.set(false)
                val prev = workerScope
                workerScope = CoroutineScope(SupervisorJob() + ioDispatcher)
                prev to pb
            }
            finishStopPlayback(detachedPlayback)
            prevScope.cancel()
            audioRouter?.stop()
        }
    }

    /**
     * Without the audio nothing the microphone hears is sent, so the call must show it muted. It says so at once, or it would
     * undo an unmute that comes right after. Never under [lock], because the call answers with its own lock held.
     */
    private fun reportAudioTaken() {
        muted.set(true)
        routeListener?.onAudioTaken()
    }

    /**
     * The WebView goes quiet and comes back with the audio focus. This runs as a task of its own, outside [lock], and reads the
     * state only then, so the last change wins.
     */
    private fun reportAudioPause() {
        controlScope.launch { if (hasOutsideMedia.get()) routeListener?.onAudioPaused(focusSuppressed.get()) }
    }

    private fun requestAudioFocusLocked(): Boolean = audioFocus.requestFocus(
        onFocusLost = { permanent ->
            focusSuppressed.set(true)
            reportAudioPause()
            if (permanent) {
                synchronized(lock) { focusHeld = false }
                reportAudioTaken()
            }
            cutPlayback()
        },
        onFocusGained = ::onFocusBack,
    )

    private fun onFocusBack() {
        focusSuppressed.set(false)
        reportAudioPause()
    }

    private fun ensurePlaybackWorkerLocked(): Channel<QueuedPcmChunk>? {
        playbackChannel?.let { existing ->
            if (playbackJob?.isActive == true && playbackHardware != null) return existing
        }
        if (focusSuppressed.get()) return null
        val hw = playbackHardware ?: playbackFactory(playbackSampleRateHz) ?: return null
        if (!focusHeld) {
            val granted = requestAudioFocusLocked()
            focusHeld = granted
            if (!granted) {
                focusSuppressed.set(true)
                runCatching { hw.release() }
                return null
            }
        }
        playbackHardware = hw
        val channel = Channel<QueuedPcmChunk>(
            capacity = LIVE_VOICE_PLAYBACK_QUEUE_CAPACITY,
            onBufferOverflow = BufferOverflow.DROP_OLDEST,
        )
        playbackChannel = channel
        val scope = workerScope
        val playbackReleased = AtomicBoolean(false)
        val releasePlayback: () -> Unit = {
            if (playbackReleased.compareAndSet(false, true)) {
                synchronized(playbackControlLock) {
                    runCatching { hw.release() }
                }
                synchronized(lock) {
                    if (playbackHardware === hw) playbackHardware = null
                }
            }
        }
        val job = scope.launch {
            try {
                for (item in channel) {
                    val canPlay = synchronized(playbackControlLock) {
                        if (item.epoch != playbackEpoch.get() || focusSuppressed.get()) {
                            false
                        } else {
                            hw.play()
                            true
                        }
                    }
                    if (!canPlay) continue
                    if (item.epoch != playbackEpoch.get() || focusSuppressed.get()) continue
                    hw.writePcm16(item.bytes)
                }
            } catch (_: CancellationException) {
                // Normal teardown.
            } catch (_: Throwable) {
                // AudioTrack interrupted during teardown.
            } finally {
                releasePlayback()
            }
        }
        job.invokeOnCompletion { releasePlayback() }
        playbackJob = job
        return channel
    }

    private fun stopCaptureLocked() {
        capturing.set(false)
        val job = captureJob
        captureJob = null
        val hw = captureHardware
        val aec = aecHandle
        // Unblock JNI readPcm16 first; worker finally handles native release().
        hw?.stopRecording()
        job?.cancel()
        if (job == null) {
            runCatching { aec?.release() }
            runCatching { hw?.release() }
            captureHardware = null
            aecHandle = null
        }
    }

    private fun detachPlaybackLocked(): Pair<LiveVoicePlaybackHardware?, Job?> {
        playbackChannel?.close()
        playbackChannel = null
        val job = playbackJob
        playbackJob = null
        val hw = playbackHardware
        if (job == null) {
            playbackHardware = null
        }
        return hw to job
    }

    private fun finishStopPlayback(detached: Pair<LiveVoicePlaybackHardware?, Job?>) {
        val (hw, job) = detached
        synchronized(playbackControlLock) {
            // Unblock JNI writePcm16 first; worker finally handles native release().
            hw?.pauseAndFlush()
        }
        job?.cancel()
        if (job == null) {
            synchronized(playbackControlLock) {
                runCatching { hw?.release() }
            }
        }
    }
}
