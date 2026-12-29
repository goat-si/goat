package si.goat.mobile.features.voice

import java.io.ByteArrayOutputStream
import java.io.File
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.log10
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.voice.live.RustWave2LiveVoiceAdapter

internal const val VOICE_SAMPLE_RATE_HZ: Int = 16_000
internal const val PHONE_VOICE_PREWARM_PATH: String = "/api/voice/prewarm"
internal const val PHONE_VOICE_TRANSCRIBE_PATH: String = "/api/voice/transcribe"

internal data class ParsedVoiceWav(
    val sampleRateHz: Int,
    val durationMs: Double,
    val bytes: ByteArray,
)

/**
 * Wraps raw 16-bit signed mono PCM samples into a canonical 44-byte RIFF/WAVE payload accepted by
 * Rust `crates/goat2-host-ws/src/ws/phone_voice.rs` (`parse_pcm16_wav`).
 */
internal fun encodePcm16Wav(pcm16Bytes: ByteArray, sampleRateHz: Int = VOICE_SAMPLE_RATE_HZ): ByteArray {
    val channels = 1
    val bitsPerSample = 16
    val byteRate = sampleRateHz * channels * (bitsPerSample / 8)
    val blockAlign = channels * (bitsPerSample / 8)
    val dataSize = pcm16Bytes.size
    val chunkSize = 36 + dataSize
    val out = ByteArray(44 + dataSize)
    fun putAscii(offset: Int, text: String) {
        for (i in text.indices) out[offset + i] = text[i].code.toByte()
    }
    fun putLe32(offset: Int, value: Int) {
        out[offset] = (value and 0xFF).toByte()
        out[offset + 1] = ((value ushr 8) and 0xFF).toByte()
        out[offset + 2] = ((value ushr 16) and 0xFF).toByte()
        out[offset + 3] = ((value ushr 24) and 0xFF).toByte()
    }
    fun putLe16(offset: Int, value: Int) {
        out[offset] = (value and 0xFF).toByte()
        out[offset + 1] = ((value ushr 8) and 0xFF).toByte()
    }
    putAscii(0, "RIFF")
    putLe32(4, chunkSize)
    putAscii(8, "WAVE")
    putAscii(12, "fmt ")
    putLe32(16, 16) // PCM fmt chunk size
    putLe16(20, 1) // AudioFormat = 1 (PCM)
    putLe16(22, channels)
    putLe32(24, sampleRateHz)
    putLe32(28, byteRate)
    putLe16(32, blockAlign)
    putLe16(34, bitsPerSample)
    putAscii(36, "data")
    putLe32(40, dataSize)
    System.arraycopy(pcm16Bytes, 0, out, 44, dataSize)
    return out
}

/** Validates a canonical 16-bit mono PCM WAV buffer (8 kHz .. 48 kHz) before uploading to `/api/voice/transcribe`. */
internal fun parsePcm16WavInfo(bytes: ByteArray): ParsedVoiceWav? {
    if (bytes.size < 44) return null
    fun ascii(offset: Int, len: Int): String = String(bytes, offset, len, Charsets.US_ASCII)
    fun u16(offset: Int): Int =
        (bytes[offset].toInt() and 0xFF) or ((bytes[offset + 1].toInt() and 0xFF) shl 8)
    fun u32(offset: Int): Int =
        (bytes[offset].toInt() and 0xFF) or
            ((bytes[offset + 1].toInt() and 0xFF) shl 8) or
            ((bytes[offset + 2].toInt() and 0xFF) shl 16) or
            ((bytes[offset + 3].toInt() and 0xFF) shl 24)

    if (ascii(0, 4) != "RIFF" || ascii(8, 4) != "WAVE") return null
    var offset = 12
    var sampleRate = 0
    var channels = 0
    var bitsPerSample = 0
    var audioFormat = 0
    var dataBytes = -1
    while (offset + 8 <= bytes.size) {
        val chunkId = ascii(offset, 4)
        val chunkSize = u32(offset + 4)
        if (chunkSize < 0 || offset + 8 + chunkSize > bytes.size) return null
        when (chunkId) {
            "fmt " -> {
                if (chunkSize < 16) return null
                audioFormat = u16(offset + 8)
                channels = u16(offset + 10)
                sampleRate = u32(offset + 12)
                bitsPerSample = u16(offset + 22)
            }
            "data" -> {
                dataBytes = chunkSize
            }
        }
        offset += 8 + chunkSize + (chunkSize and 1)
    }
    if (audioFormat != 1 || channels != 1 || bitsPerSample != 16) return null
    if (sampleRate !in 8_000..48_000 || dataBytes <= 0 || dataBytes % 2 != 0) return null
    val sampleCount = dataBytes / 2
    val durationMs = (sampleCount.toDouble() * 1000.0) / sampleRate.toDouble()
    if (!durationMs.isFinite() || durationMs <= 0.0) return null
    return ParsedVoiceWav(sampleRateHz = sampleRate, durationMs = durationMs, bytes = bytes)
}

private const val BASE64_ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"

/** Pure-Kotlin RFC 4648 standard Base64 encoder (safe on JVM unit tests & Android minSdk 24). */
internal fun encodeBase64Standard(bytes: ByteArray): String {
    if (bytes.isEmpty()) return ""
    val out = StringBuilder(((bytes.size + 2) / 3) * 4)
    var i = 0
    while (i < bytes.size) {
        val b0 = bytes[i].toInt() and 0xFF
        val has1 = i + 1 < bytes.size
        val has2 = i + 2 < bytes.size
        val b1 = if (has1) bytes[i + 1].toInt() and 0xFF else 0
        val b2 = if (has2) bytes[i + 2].toInt() and 0xFF else 0
        val triple = (b0 shl 16) or (b1 shl 8) or b2
        out.append(BASE64_ALPHABET[(triple ushr 18) and 0x3F])
        out.append(BASE64_ALPHABET[(triple ushr 12) and 0x3F])
        out.append(if (has1) BASE64_ALPHABET[(triple ushr 6) and 0x3F] else '=')
        out.append(if (has2) BASE64_ALPHABET[triple and 0x3F] else '=')
        i += 3
    }
    return out.toString()
}

internal interface VoiceAudioCaptureBackend {
    suspend fun requestPermission(): VoicePermission
    suspend fun startRecording(maxDurationSeconds: Int, sampleRateHz: Int = VOICE_SAMPLE_RATE_HZ)
    suspend fun stopRecording(): ByteArray?

    /** Gets the loudness of each recorded piece in dBFS, on the recorder's thread. */
    fun setLevelListener(listener: ((db: Double) -> Unit)?) = Unit
    fun release()
}

/** The loudness of little-endian 16-bit samples in dBFS: 0 is the loudest possible, and silence is the floor. */
internal fun pcm16LevelDb(pcm16Bytes: ByteArray, length: Int = pcm16Bytes.size): Double {
    val samples = length.coerceIn(0, pcm16Bytes.size) / 2
    if (samples == 0) return SILENCE_DB
    var energy = 0.0
    for (i in 0 until samples) {
        val sample = ((pcm16Bytes[2 * i + 1].toInt() shl 8) or (pcm16Bytes[2 * i].toInt() and 0xFF)) / 32768.0
        energy += sample * sample
    }
    return (10.0 * log10(energy / samples)).coerceAtLeast(SILENCE_DB)
}

private const val SILENCE_DB = -160.0

/**
 * Activity-backed `RECORD_AUDIO` runtime permission hook for [AndroidPcmVoiceCaptureBackend].
 * `MainActivity` registers its `ActivityResultContracts.RequestPermission` launcher on create and
 * detaches on destroy so microphone capture prompts cleanly when tapped without crashing with
 * `SecurityException`. Headless tests without an activity still observe `granted = false`.
 */
internal object VoiceAudioPermissionHost {
    private val lock = Any()
    @Volatile
    private var appContext: android.content.Context? = null
    private var activeToken: Any? = null
    private var activeRequester: (suspend () -> VoicePermission)? = null

    fun setApplicationContext(context: android.content.Context?) {
        appContext = context?.applicationContext
    }

    fun registerActivityRequester(requester: suspend () -> VoicePermission): AutoCloseable {
        val token = Any()
        synchronized(lock) {
            activeToken = token
            activeRequester = requester
        }
        return AutoCloseable {
            synchronized(lock) {
                if (activeToken === token) {
                    activeToken = null
                    activeRequester = null
                }
            }
        }
    }

    suspend fun requestPermission(): VoicePermission {
        val requester = synchronized(lock) { activeRequester }
        if (requester != null) return requester()
        val ctx = appContext ?: return VoicePermission(granted = false, canAskAgain = false)
        val granted = runCatching {
            androidx.core.content.ContextCompat.checkSelfPermission(
                ctx,
                android.Manifest.permission.RECORD_AUDIO,
            ) == android.content.pm.PackageManager.PERMISSION_GRANTED
        }.getOrDefault(false)
        return VoicePermission(granted = granted, canAskAgain = false)
    }
}

/**
 * Default Android `AudioRecord` PCM16 mono capture backend.
 * Checks `Manifest.permission.RECORD_AUDIO` (or delegates to an injected runtime permission requester
 * or [VoiceAudioPermissionHost]) rather than assuming permission is granted, so denied permission
 * surfaces `MIC_REQUIRED` cleanly instead of crashing `AudioRecord` with `SecurityException`.
 */
internal class AndroidPcmVoiceCaptureBackend(
    private val context: android.content.Context? = null,
    private val permissionRequester: (suspend () -> VoicePermission)? = null,
) : VoiceAudioCaptureBackend {
    private val recording = AtomicBoolean(false)

    @Volatile
    private var captureThread: Thread? = null

    /** Filled on [captureThread] and read when the recording stops. A ByteArrayOutputStream locks itself. */
    @Volatile
    private var pcmBuffer: ByteArrayOutputStream? = null

    @Volatile
    private var levelListener: ((Double) -> Unit)? = null

    override fun setLevelListener(listener: ((db: Double) -> Unit)?) {
        levelListener = listener
    }

    override suspend fun requestPermission(): VoicePermission {
        permissionRequester?.let { return it() }
        val ctx = context
        if (ctx != null) {
            val granted = runCatching {
                androidx.core.content.ContextCompat.checkSelfPermission(
                    ctx,
                    android.Manifest.permission.RECORD_AUDIO,
                ) == android.content.pm.PackageManager.PERMISSION_GRANTED
            }.getOrDefault(false)
            return VoicePermission(granted = granted, canAskAgain = false)
        }
        return VoiceAudioPermissionHost.requestPermission()
    }

    override suspend fun startRecording(maxDurationSeconds: Int, sampleRateHz: Int) = withContext(Dispatchers.IO) {
        if (!recording.compareAndSet(false, true)) {
            throw VoiceTranscriptionException("voice-operation-busy", "Voice recording is already active.")
        }
        val minBuf = runCatching {
            android.media.AudioRecord.getMinBufferSize(
                sampleRateHz,
                android.media.AudioFormat.CHANNEL_IN_MONO,
                android.media.AudioFormat.ENCODING_PCM_16BIT,
            )
        }.getOrDefault(-1)
        if (minBuf <= 0) {
            recording.set(false)
            throw VoiceTranscriptionException("unavailable", "Microphone audio capture is unavailable on this device.")
        }
        val audioRecord = try {
            @Suppress("MissingPermission")
            android.media.AudioRecord(
                android.media.MediaRecorder.AudioSource.MIC,
                sampleRateHz,
                android.media.AudioFormat.CHANNEL_IN_MONO,
                android.media.AudioFormat.ENCODING_PCM_16BIT,
                minBuf * 2,
            )
        } catch (se: SecurityException) {
            recording.set(false)
            throw VoiceTranscriptionException("permission-denied", se.message)
        } catch (t: Throwable) {
            recording.set(false)
            throw VoiceTranscriptionException("unavailable", t.message)
        }
        if (audioRecord.state != android.media.AudioRecord.STATE_INITIALIZED) {
            runCatching { audioRecord.release() }
            recording.set(false)
            throw VoiceTranscriptionException("unavailable", "Could not initialize microphone recorder.")
        }
        val buffer = ByteArrayOutputStream()
        pcmBuffer = buffer
        val maxBytes = maxDurationSeconds.coerceIn(1, VOICE_RECORDING_LIMIT_SECONDS) * sampleRateHz * 2
        val thread = Thread({
            val chunk = ByteArray(minBuf)
            try {
                audioRecord.startRecording()
                while (recording.get() && buffer.size() < maxBytes) {
                    val read = audioRecord.read(chunk, 0, chunk.size)
                    if (read > 0) {
                        val toWrite = minOf(read, maxBytes - buffer.size())
                        if (toWrite > 0) buffer.write(chunk, 0, toWrite)
                        runCatching { levelListener?.invoke(pcm16LevelDb(chunk, read)) }
                    } else if (read < 0) {
                        break
                    }
                }
            } catch (error: Throwable) {
                // Nobody else catches what this thread throws. What was heard until now is kept.
                GoatCoreLog.w("Voice recording ended early: ${error.javaClass.simpleName}")
            } finally {
                runCatching { audioRecord.stop() }
                runCatching { audioRecord.release() }
            }
        }, "goat-voice-pcm-capture")
        captureThread = thread
        thread.start()
    }

    override suspend fun stopRecording(): ByteArray? = withContext(Dispatchers.IO) {
        recording.set(false)
        captureThread?.let { t -> runCatching { t.join(2_000L) } }
        captureThread = null
        val pcm = pcmBuffer?.toByteArray()
        pcmBuffer = null
        if (pcm == null || pcm.isEmpty()) null else encodePcm16Wav(pcm, VOICE_SAMPLE_RATE_HZ)
    }

    override fun release() {
        recording.set(false)
        captureThread = null
        pcmBuffer = null
    }
}

/**
 * Live host-backed [VoiceTranscriber] wiring `/api/voice/prewarm` and `/api/voice/transcribe`
 * over Pen HTTP (`LiveViewHostRpc.performDeviceHttpPost`), matching Rust
 * `crates/goat2-host-ws/src/ws/phone_voice.rs` and RN `environmentWavTranscriber.ts`.
 */
internal class HostVoiceWavTranscriber(
    private val coreClient: GoatCoreClient,
    private val captureBackend: VoiceAudioCaptureBackend = AndroidPcmVoiceCaptureBackend(),
    private val environmentIdProvider: () -> String? = {
        coreClient.workspace.value.hosts.firstOrNull { it.isActive && it.isOnline }?.id
            ?: coreClient.workspace.value.hosts.firstOrNull { it.isOnline }?.id
    },
) : VoiceTranscriber {
    private val recordedWavsByUri = ConcurrentHashMap<String, ByteArray>()

    override val preparesInParallel: Boolean = true

    override fun checkPreconditions(locale: String) {
        liveRpc()
        if (environmentIdProvider() == null) {
            throw VoiceTranscriptionException("unavailable", "Connect to a host for voice transcription.")
        }
    }

    private fun liveRpc(): LiveViewHostRpc =
        coreClient as? LiveViewHostRpc
            ?: throw VoiceTranscriptionException("unavailable", "Live voice host is unavailable.")

    override suspend fun requestPermission(): VoicePermission = captureBackend.requestPermission()

    private fun classifyVoiceFailure(res: CoreValueResult.Failure, fallbackCode: String): VoiceTranscriptionException {
        val msg = res.message.trim()
        val lower = msg.lowercase(java.util.Locale.US)
        val isUnavailable = res.isUnavailable ||
            lower.contains("503") ||
            lower.contains("404") ||
            lower.contains("405") ||
            lower.contains("501") ||
            lower.contains("not available") ||
            lower.contains("unavailable")
        val voiceMessage = when {
            lower.contains("device preview") || lower.contains("device request failed") ->
                if (isUnavailable) "Voice transcription is unavailable on this host." else "Voice transcription request failed."
            msg.isNotEmpty() -> msg
            isUnavailable -> "Voice transcription is unavailable on this host."
            else -> "Voice transcription request failed."
        }
        return VoiceTranscriptionException(
            code = if (isUnavailable) "unavailable" else fallbackCode,
            message = voiceMessage,
        )
    }

    override suspend fun prepare(locale: String) {
        val envId = environmentIdProvider()
            ?: throw VoiceTranscriptionException("unavailable", "Connect to a host for voice transcription.")
        val body = JSONObject().apply {
            locale.trim().takeIf { it.isNotEmpty() && !it.equals("auto", ignoreCase = true) }?.let {
                put("locale", it.take(64))
            }
        }.toString()
        val res = liveRpc().performDeviceHttpPost(envId, PHONE_VOICE_PREWARM_PATH, body)
        if (res is CoreValueResult.Failure) {
            throw classifyVoiceFailure(res, fallbackCode = "prepare-failed")
        }
    }

    override suspend fun record(forDurationSeconds: Int) {
        captureBackend.startRecording(forDurationSeconds, VOICE_SAMPLE_RATE_HZ)
    }

    override fun setMeterListener(listener: ((db: Double) -> Unit)?) = captureBackend.setLevelListener(listener)

    override suspend fun stop(): String? {
        val wavBytes = captureBackend.stopRecording() ?: return null
        if (wavBytes.isEmpty()) return null
        val uri = "mem://voice-${UUID.randomUUID()}.wav"
        recordedWavsByUri[uri] = wavBytes
        return uri
    }

    override suspend fun transcribe(uri: String, locale: String): String {
        val rawBytes = recordedWavsByUri[uri]
            ?: runCatching { File(uri).takeIf { it.isFile }?.readBytes() }.getOrNull()
            ?: throw VoiceTranscriptionException("transcription-failed", "Recorded audio clip is unavailable.")
        val parsed = parsePcm16WavInfo(rawBytes)
            ?: throw VoiceTranscriptionException("transcription-failed", "Invalid PCM16 WAV audio payload.")
        val envId = environmentIdProvider()
            ?: throw VoiceTranscriptionException("unavailable", "Connect to a host for voice transcription.")
        val payload = JSONObject().apply {
            put("audioBase64", encodeBase64Standard(parsed.bytes))
            put("mimeType", "audio/wav")
            put("sampleRateHz", parsed.sampleRateHz)
            put("durationMs", parsed.durationMs)
            locale.trim().takeIf { it.isNotEmpty() && !it.equals("auto", ignoreCase = true) }?.let {
                put("locale", it.take(64))
            }
        }.toString()
        val res = try {
            liveRpc().performDeviceHttpPost(envId, PHONE_VOICE_TRANSCRIBE_PATH, payload)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (t: Throwable) {
            throw VoiceTranscriptionException("transcription-failed", t.message)
        }
        return when (res) {
            is CoreValueResult.Failure -> throw classifyVoiceFailure(res, fallbackCode = "transcription-failed")
            is CoreValueResult.Success -> runCatching {
                val env = RustWave2LiveVoiceAdapter.create(envId).parseVoiceHttpResponseJson("voice_transcribe", 200, res.value)
                JSONObject(env.payloadJson).getJSONObject("transcript").optString("text", "")
            }.getOrDefault("")
        }
    }

    override fun release(uri: String?) {
        if (uri != null) {
            recordedWavsByUri.remove(uri)
        }
        captureBackend.release()
    }
}
