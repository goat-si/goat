package si.goat.mobile.features.voice

import android.content.res.Resources
import androidx.compose.runtime.Composable
import java.util.Locale
import kotlin.math.floor
import kotlin.math.pow
import kotlin.math.sqrt
import si.goat.mobile.R
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.features.liveview.overlay.resolve

enum class VoicePhase { IDLE, PREPARING, RECORDING, TRANSCRIBING, ERROR }

enum class VoiceErrorAction { RETRY, SETTINGS }

sealed interface VoiceLocation {
    data object ThisDevice : VoiceLocation
    data class Remote(val label: String) : VoiceLocation
}

data class VoiceInputState(
    val phase: VoicePhase = VoicePhase.IDLE,
    val error: Wave11FText? = null,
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
private fun startsWithWhitespace(value: String): Boolean = value.firstOrNull()?.isWhitespace() == true
private fun endsWithWhitespace(value: String): Boolean = value.lastOrNull()?.isWhitespace() == true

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
        (right.isEmpty() || startsWithWhitespace(right))
    val trailing = (!auto || AUTO_TRANSCRIPT_END.containsMatchIn(replacement)) &&
        rightEdge.containsMatchIn(right) &&
        (left.isEmpty() || endsWithWhitespace(left))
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
    val status: Wave11FText?,
    val destination: Wave11FText? = null,
    val showStopAndSend: Boolean = false,
)

@Composable
fun VoicePresentation.resolveStatus(): String? {
    val base = status?.resolve() ?: return null
    val dest = destination?.resolve() ?: return base
    return "$base \u00B7 $dest"
}

fun VoicePresentation.resolveStatus(resources: Resources): String? {
    val base = status?.resolve(resources) ?: return null
    val dest = destination?.resolve(resources) ?: return base
    return "$base \u00B7 $dest"
}

/** Destination copy matching RN voiceTranscriptionDestination (voiceInputPresentation.ts:5-13). */
fun voiceDestinationText(location: VoiceLocation?): Wave11FText? = when (location) {
    null -> null
    VoiceLocation.ThisDevice -> Wave11FText.Res(R.string.w11f_voice_on_this_device)
    is VoiceLocation.Remote -> {
        val trimmed = location.label.trim()
        if (trimmed.isEmpty()) null else Wave11FText.Res(R.string.w11f_voice_on_label, trimmed)
    }
}

/**
 * Default Android transcriber gate matching RN apps/mobile/src/native/voiceTranscription.ts:3-12.
 * Production Android has no local or PCM WAV remote transcriber, so this returns null.
 */
fun defaultVoiceTranscriber(): VoiceTranscriber? = null

/**
 * Availability gate matching RN VoiceAvailabilityObserver.tsx:38-65 and
 * useVoiceInputController.ts:86-88.
 */
fun resolveVoiceInputAvailability(
    hasTranscriber: Boolean,
    otherSessionActive: Boolean = false,
): Boolean = hasTranscriber && !otherSessionActive

/** Port of resolveVoiceComposerPresentation (voiceInputPresentation.ts) plus RN ThreadComposer.tsx:1171-1178. */
fun voicePresentation(
    state: VoiceInputState,
    isAvailable: Boolean = true,
    canStopAndSend: Boolean = true,
): VoicePresentation {
    return when (state.phase) {
        VoicePhase.IDLE -> VoicePresentation(
            showMic = isAvailable,
            showSend = true,
            showCancel = false,
            showConfirm = false,
            confirmEnabled = false,
            status = null,
            destination = null,
            showStopAndSend = false,
        )
        VoicePhase.ERROR -> VoicePresentation(
            showMic = isAvailable,
            showSend = true,
            showCancel = false,
            showConfirm = false,
            confirmEnabled = false,
            status = state.error,
            destination = null,
            showStopAndSend = false,
        )
        VoicePhase.PREPARING -> VoicePresentation(
            showMic = false,
            showSend = false,
            showCancel = true,
            showConfirm = true,
            confirmEnabled = false,
            status = Wave11FText.Res(R.string.w11f_voice_preparing),
            destination = null,
            showStopAndSend = false,
        )
        VoicePhase.RECORDING -> VoicePresentation(
            showMic = false,
            showSend = false,
            showCancel = true,
            showConfirm = true,
            confirmEnabled = true,
            status = Wave11FText.Res(
                R.string.w11f_voice_recording_time,
                formatVoiceRecordingTime(state.elapsedSeconds),
            ),
            destination = voiceDestinationText(state.location),
            showStopAndSend = canStopAndSend,
        )
        VoicePhase.TRANSCRIBING -> VoicePresentation(
            showMic = false,
            showSend = false,
            showCancel = true,
            showConfirm = true,
            confirmEnabled = false,
            status = Wave11FText.Res(R.string.w11f_voice_transcribing),
            destination = voiceDestinationText(state.location),
            showStopAndSend = false,
        )
    }
}

object VoiceInputMessages {
    val DRAFT_UNAVAILABLE: Wave11FText = Wave11FText.Res(R.string.w11f_voice_err_draft_unavailable)
    val ALREADY_ACTIVE: Wave11FText = Wave11FText.Res(R.string.w11f_voice_err_already_active)
    val NOT_AVAILABLE: Wave11FText = Wave11FText.Res(R.string.w11f_voice_err_not_available)
    val MIC_REQUIRED: Wave11FText = Wave11FText.Res(R.string.w11f_voice_err_mic_required)
    val CALL_HAS_MICROPHONE: Wave11FText = Wave11FText.Res(R.string.b22_voice_call_has_mic)
    val BUSY: Wave11FText = Wave11FText.Res(R.string.w11f_voice_err_busy)
    val UNSUPPORTED_LOCALE: Wave11FText = Wave11FText.Res(R.string.w11f_voice_err_unsupported_locale)
    val PREPARE_FAILED: Wave11FText = Wave11FText.Res(R.string.w11f_voice_err_prepare_failed)
    val START_FAILED: Wave11FText = Wave11FText.Res(R.string.w11f_voice_err_start_failed)
    val FINISH_FAILED: Wave11FText = Wave11FText.Res(R.string.w11f_voice_err_finish_failed)
    val STALE: Wave11FText = Wave11FText.Res(R.string.w11f_voice_err_stale)
    val NO_SPEECH: Wave11FText = Wave11FText.Res(R.string.w11f_voice_err_no_speech)
    val TRANSCRIBE_FAILED: Wave11FText = Wave11FText.Res(R.string.w11f_voice_err_transcribe_failed)
    val BACKGROUND: Wave11FText = Wave11FText.Res(R.string.w11f_voice_err_background)
    val INTERRUPTED: Wave11FText = Wave11FText.Res(R.string.w11f_voice_err_interrupted)
}

data class VoicePermission(val granted: Boolean, val canAskAgain: Boolean)

class VoiceTranscriptionException(val code: String?, message: String? = null) : Exception(message)

interface VoiceTranscriber {
    /** When true, [prepare] (e.g. remote `/api/voice/prewarm`) runs non-blocking in parallel with mic startup. */
    val preparesInParallel: Boolean get() = false
    fun checkPreconditions(locale: String) = Unit
    suspend fun requestPermission(): VoicePermission
    suspend fun prepare(locale: String)
    suspend fun record(forDurationSeconds: Int)

    /** Gets the loudness in dBFS while a recording runs, from a thread of the recorder. Null stops that. */
    fun setMeterListener(listener: ((db: Double) -> Unit)?) = Unit
    suspend fun stop(): String?
    suspend fun transcribe(uri: String, locale: String): String
    fun release(uri: String?)
}

interface VoiceDraftBinding {
    fun capture(): VoiceDraftSnapshot?
    fun commit(text: String, caret: Int)
}
