package si.goat.mobile.features.voiceinput

import java.util.Locale
import kotlin.math.floor
import kotlin.math.pow
import kotlin.math.sqrt

enum class VoicePhase { IDLE, PREPARING, RECORDING, TRANSCRIBING, ERROR }

enum class VoiceErrorAction { RETRY, SETTINGS }

sealed interface VoiceLocation {
    data object ThisDevice : VoiceLocation
    data class Remote(val label: String) : VoiceLocation
}

data class VoiceInputState(
    val phase: VoicePhase = VoicePhase.IDLE,
    val error: String? = null,
    val errorAction: VoiceErrorAction? = null,
    val location: VoiceLocation? = null,
    val elapsedSeconds: Double = 0.0,
    val level: Double = 0.0,
) {
    val blocksSubmission: Boolean
        get() = phase == VoicePhase.PREPARING ||
            phase == VoicePhase.RECORDING ||
            phase == VoicePhase.TRANSCRIBING
}

data class VoiceDraftSnapshot(
    val ownerKey: String,
    val text: String,
    val selectionStart: Int,
    val selectionEnd: Int,
    val revision: Long,
)

sealed interface VoiceTranscriptCommit {
    data class Committed(val text: String, val caret: Int) : VoiceTranscriptCommit
    data object Stale : VoiceTranscriptCommit
    data object Empty : VoiceTranscriptCommit
}

const val VOICE_RECORDING_LIMIT_SECONDS = 300

val VOICE_SPACELESS_LANGUAGES: Set<String> = setOf("ja", "zh", "cmn", "yue", "th", "lo", "km", "my")

/**
 * Merge a transcript into the captured draft.
 * Port of resolveTranscriptCommit (packages/client-runtime/src/voice-input/controller.ts)
 * and replaceTextRange (packages/goat2-client/src/shared/composerTrigger.ts).
 */
fun resolveVoiceTranscriptCommit(
    captured: VoiceDraftSnapshot,
    current: VoiceDraftSnapshot?,
    transcript: String,
    locale: String,
): VoiceTranscriptCommit {
    if (
        current == null ||
        current.ownerKey != captured.ownerKey ||
        current.text != captured.text ||
        current.revision != captured.revision
    ) {
        return VoiceTranscriptCommit.Stale
    }
    val replacement = transcript.trim()
    if (replacement.isEmpty()) return VoiceTranscriptCommit.Empty

    val language = locale.split(LOCALE_SEPARATOR).firstOrNull().orEmpty().lowercase(Locale.ROOT)
    val insertion = if (
        captured.selectionStart == captured.selectionEnd &&
        language !in VOICE_SPACELESS_LANGUAGES
    ) {
        val (leading, trailing) = edgeSpaces(
            text = captured.text,
            caret = captured.selectionStart,
            replacement = replacement,
            language = language,
        )
        (if (leading) " " else "") + replacement + (if (trailing) " " else "")
    } else {
        replacement
    }
    val (text, caret) = replaceTextRange(
        captured.text,
        captured.selectionStart,
        captured.selectionEnd,
        insertion,
    )
    return VoiceTranscriptCommit.Committed(text, caret)
}

private val LOCALE_SEPARATOR = Regex("[-_]")

// Edge tests from packages/client-runtime/src/voice-input/controller.ts:103-104.
// JS \p{Script=Latin} is Kotlin \p{IsLatin}. Java treats an unescaped '['
// inside a character class as a nested class, so a literal '[' is written '\['.
private val AUTO_LEFT_EDGE = Regex("""[A-Za-z0-9.!?,:;)\]}'"]$""")
private val OTHER_LEFT_EDGE = Regex("""(?:\p{L}|\p{M}|\p{N}|[.!?,:;)\]}'"])$""")
private val AUTO_RIGHT_EDGE = Regex("""^[A-Za-z0-9(\[{'"]""")
private val OTHER_RIGHT_EDGE = Regex("""^[\p{L}\p{M}\p{N}(\[{'"]""")
private val AUTO_TRANSCRIPT_START = Regex("""^[\p{IsLatin}\p{N}]""")
private val AUTO_TRANSCRIPT_END = Regex("""(?:\p{IsLatin}|\p{N})$""")
private val STARTS_WITH_WHITESPACE = Regex("""(?U)^\s""")
private val ENDS_WITH_WHITESPACE = Regex("""(?U)\s$""")

private fun edgeSpaces(
    text: String,
    caret: Int,
    replacement: String,
    language: String,
): Pair<Boolean, Boolean> {
    val auto = language == "auto"
    val left = text.sliceClamped((caret - 2).coerceAtLeast(0), caret)
    val right = text.sliceClamped(caret, caret + 2)
    val leftEdge = if (auto) AUTO_LEFT_EDGE else OTHER_LEFT_EDGE
    val rightEdge = if (auto) AUTO_RIGHT_EDGE else OTHER_RIGHT_EDGE
    val leading = (!auto || AUTO_TRANSCRIPT_START.containsMatchIn(replacement)) &&
        leftEdge.containsMatchIn(left) &&
        (right.isEmpty() || STARTS_WITH_WHITESPACE.containsMatchIn(right))
    val trailing = (!auto || AUTO_TRANSCRIPT_END.containsMatchIn(replacement)) &&
        rightEdge.containsMatchIn(right) &&
        (left.isEmpty() || ENDS_WITH_WHITESPACE.containsMatchIn(left))
    return leading to trailing
}

private fun String.sliceClamped(start: Int, end: Int): String {
    val safeStart = start.coerceIn(0, length)
    val safeEnd = end.coerceIn(safeStart, length)
    return substring(safeStart, safeEnd)
}

private fun replaceTextRange(
    text: String,
    rangeStart: Int,
    rangeEnd: Int,
    replacement: String,
): Pair<String, Int> {
    val safeStart = rangeStart.coerceIn(0, text.length)
    val safeEnd = rangeEnd.coerceIn(safeStart, text.length)
    val next = text.substring(0, safeStart) + replacement + text.substring(safeEnd)
    return next to (safeStart + replacement.length)
}

private const val VOICE_NOISE_FLOOR_DB = -60.0
private val VOICE_NOISE_FLOOR_AMPLITUDE = 10.0.pow(VOICE_NOISE_FLOOR_DB / 20.0)

/** Port of normalizeVoiceInputDecibels (apps/mobile/src/features/voice-input/voiceInputMetering.ts). */
fun voiceMeterLevel(db: Double?): Double {
    if (db == null || !db.isFinite()) return 0.0
    if (db <= VOICE_NOISE_FLOOR_DB) return 0.0
    if (db >= 0.0) return 1.0
    val amplitude = 10.0.pow(db / 20.0)
    return sqrt((amplitude - VOICE_NOISE_FLOOR_AMPLITUDE) / (1.0 - VOICE_NOISE_FLOOR_AMPLITUDE))
}

const val VOICE_WAVEFORM_SAMPLES = 64

/** "m:ss" from a floored, non-negative duration. */
fun formatVoiceRecordingTime(elapsedSeconds: Double): String {
    val whole = if (elapsedSeconds.isFinite()) floor(elapsedSeconds) else 0.0
    val clamped = if (whole > 0.0) whole.toLong() else 0L
    val minutes = clamped / 60L
    val seconds = (clamped % 60L).toString().padStart(2, '0')
    return minutes.toString() + ":" + seconds
}

data class VoicePresentation(
    val showMic: Boolean,
    val showSend: Boolean,
    val showCancel: Boolean,
    val showConfirm: Boolean,
    val confirmEnabled: Boolean,
    val status: String?,
)

/** Port of resolveVoiceComposerPresentation (voiceInputPresentation.ts). */
fun voicePresentation(state: VoiceInputState): VoicePresentation {
    return when (state.phase) {
        VoicePhase.IDLE -> VoicePresentation(
            showMic = true,
            showSend = true,
            showCancel = false,
            showConfirm = false,
            confirmEnabled = false,
            status = null,
        )
        VoicePhase.ERROR -> VoicePresentation(
            showMic = true,
            showSend = true,
            showCancel = false,
            showConfirm = false,
            confirmEnabled = false,
            status = state.error,
        )
        VoicePhase.PREPARING -> VoicePresentation(
            showMic = false,
            showSend = false,
            showCancel = true,
            showConfirm = true,
            confirmEnabled = false,
            status = "Preparing",
        )
        VoicePhase.RECORDING -> VoicePresentation(
            showMic = false,
            showSend = false,
            showCancel = true,
            showConfirm = true,
            confirmEnabled = true,
            status = "Recording " + formatVoiceRecordingTime(state.elapsedSeconds) + destinationSuffix(state.location),
        )
        VoicePhase.TRANSCRIBING -> VoicePresentation(
            showMic = false,
            showSend = false,
            showCancel = true,
            showConfirm = true,
            confirmEnabled = false,
            status = "Transcribing" + destinationSuffix(state.location),
        )
    }
}

private fun destinationSuffix(location: VoiceLocation?): String {
    val destination = when (location) {
        null -> return ""
        VoiceLocation.ThisDevice -> "on this device"
        is VoiceLocation.Remote -> "on " + location.label
    }
    return " \u00B7 " + destination
}

object VoiceInputMessages {
    const val DRAFT_UNAVAILABLE = "This draft is no longer available."
    const val ALREADY_ACTIVE = "Another voice recording is already active."
    const val NOT_AVAILABLE = "Voice transcription is not available."
    const val MIC_REQUIRED = "Microphone access is required for voice input."
    const val BUSY = "Voice transcription is still finishing. Try again shortly."
    const val UNSUPPORTED_LOCALE = "Voice transcription is not available for this language."
    const val PREPARE_FAILED = "Could not prepare voice transcription."
    const val START_FAILED = "Could not start voice recording."
    const val FINISH_FAILED = "Could not finish voice recording."
    const val STALE = "The draft changed while voice input was running. The transcript was not added."
    const val NO_SPEECH = "No speech was detected."
    const val TRANSCRIBE_FAILED = "Could not transcribe this recording."
    const val BACKGROUND = "Voice input stopped when the app moved to the background."
    const val INTERRUPTED = "Voice recording was interrupted."
}

data class VoicePermission(val granted: Boolean, val canAskAgain: Boolean)

class VoiceTranscriptionException(val code: String?, message: String? = null) : Exception(message)

interface VoiceTranscriber {
    suspend fun requestPermission(): VoicePermission
    suspend fun prepare(locale: String)
    suspend fun record(forDurationSeconds: Int)
    suspend fun stop(): String?
    suspend fun transcribe(uri: String, locale: String): String
    fun release(uri: String?)
}

interface VoiceDraftBinding {
    fun capture(): VoiceDraftSnapshot?
    fun commit(text: String, caret: Int)
}
