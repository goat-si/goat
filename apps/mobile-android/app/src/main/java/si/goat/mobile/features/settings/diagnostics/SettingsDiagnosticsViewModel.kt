package si.goat.mobile.features.settings.diagnostics

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.settings.RustWave2SettingsAdapter
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone

/** Startup crash log availability (RN SettingsDiagnosticsRouteScreen.tsx:40). */
enum class SettingsStartupCrashLogStatus {
    KEPT,
    DISABLED,
    UNREADABLE,
}

/** One redacted startup or fatal crash record (RN crash-log-model.ts:8-13). */
data class SettingsCrashRecord(
    val timestampMillis: Long,
    val timestampLabel: String,
    val description: String,
    val frames: List<String> = emptyList(),
    val detail: String = description,
)

/**
 * What the app's own crash history holds (RN SettingsDiagnosticsRouteScreen.tsx:33-43 CrashLogState).
 * [recordedLog] is false when the history could not be read.
 */
data class SettingsCrashLogSnapshot(
    val records: List<SettingsCrashRecord> = emptyList(),
    val startupLog: SettingsStartupCrashLogStatus = SettingsStartupCrashLogStatus.KEPT,
    val recordedLog: Boolean = true,
)

/**
 * Reads crash records on this device. RN reads its logs locally (expo-updates and the fatal error file,
 * SettingsDiagnosticsRouteScreen.tsx:49-79); nothing goes through the host.
 */
fun interface SettingsCrashLogSource {
    suspend fun load(nowMillis: Long): SettingsCrashLogSnapshot
}

/**
 * Thread stream lines (RN ThreadStreamsSection.tsx:18-33, readThreadStreamDiagnostics).
 */
fun interface SettingsStreamDiagnosticsSource {
    fun lines(): List<String>
}

/** Stream diagnostics source that emits live snapshots as thread stream frames arrive. */
interface ObservableSettingsStreamDiagnosticsSource : SettingsStreamDiagnosticsSource {
    val linesFlow: StateFlow<List<String>>
}

/**
 * In-process thread stream diagnostics registry so Settings > Diagnostics actively tracks live
 * thread stream events (metadata-only: ids, counts, UTF-16 reply char counts, bounded transitions,
 * timestamps — NEVER message text) with identifier redaction and bounded retention (20 threads /
 * 12 transitions), matching iOS Build 19 `LiveStreamDiagnosticsStore.swift` (`seq 847`).
 */
object SettingsThreadStreamDiagnosticsRegistry : ObservableSettingsStreamDiagnosticsSource {
    private const val MAX_TRACKED_THREADS = 20
    private const val MAX_TRANSITIONS_PER_THREAD = 12

    private data class StreamTelemetry(
        val env: String,
        val state: String,
        val events: Int,
        val chars: Long,
        val lastSeq: Long?,
        val updatedMs: Long,
        val transitions: ArrayDeque<String>,
    )

    private val lock = Any()
    private val entries = LinkedHashMap<String, String>()
    private val telemetryByThread = LinkedHashMap<String, StreamTelemetry>()
    private val _linesFlow = MutableStateFlow<List<String>>(emptyList())
    override val linesFlow: StateFlow<List<String>> = _linesFlow.asStateFlow()

    fun record(threadId: String, formattedBlock: String) {
        val scrubbed = RustWave2SettingsAdapter.redactDiagnosticsText(formattedBlock)
        synchronized(lock) {
            entries.remove(threadId)
            entries[threadId] = scrubbed
            trimLocked()
            _linesFlow.value = entries.values.toList().asReversed()
        }
    }

    /** Records a live thread stream event using strictly metadata (NEVER message text). */
    fun recordStreamEvent(
        environmentId: String,
        threadId: String,
        eventKind: String,
        deltaChars: Int = 0,
        eventCountDelta: Int = 1,
        isStreaming: Boolean? = null,
        seq: Long? = null,
        nowMs: Long = System.currentTimeMillis(),
    ) {
        val cleanThread = threadId.trim()
        if (cleanThread.isEmpty()) return
        val cleanEnv = environmentId.trim().ifEmpty { "local" }
        val safeDeltaChars = deltaChars.coerceAtLeast(0).toLong()
        val safeEvents = eventCountDelta.coerceAtLeast(1)
        synchronized(lock) {
            val prev = telemetryByThread.remove(cleanThread)
            val nextEvents = ((prev?.events ?: 0).toLong() + safeEvents.toLong()).coerceAtMost(Int.MAX_VALUE.toLong()).toInt()
            val prevChars = prev?.chars ?: 0L
            val nextChars = if (Long.MAX_VALUE - prevChars < safeDeltaChars) Long.MAX_VALUE else prevChars + safeDeltaChars
            val nextState = when (isStreaming) {
                true -> "streaming"
                false -> "idle"
                null -> prev?.state ?: "live"
            }
            val nextSeq = when {
                seq == null -> prev?.lastSeq
                prev?.lastSeq == null -> seq
                else -> maxOf(prev.lastSeq, seq)
            }
            val transitions = prev?.transitions ?: ArrayDeque(MAX_TRANSITIONS_PER_THREAD)
            if (transitions.size >= MAX_TRANSITIONS_PER_THREAD) transitions.removeFirst()
            transitions.addLast(eventKind)
            val next = StreamTelemetry(
                env = cleanEnv,
                state = nextState,
                events = nextEvents,
                chars = nextChars,
                lastSeq = nextSeq,
                updatedMs = nowMs,
                transitions = transitions,
            )
            telemetryByThread[cleanThread] = next
            val rawBlock = buildString {
                append("thread=").append(cleanThread)
                append(" env=").append(next.env)
                append(" state=").append(next.state)
                append(" events=").append(next.events)
                append(" chars=").append(next.chars)
                next.lastSeq?.let { append(" seq=").append(it) }
                append(" updatedMs=").append(next.updatedMs)
                if (next.transitions.isNotEmpty()) {
                    append(" last=").append(next.transitions.joinToString(","))
                }
            }
            val scrubbed = RustWave2SettingsAdapter.redactDiagnosticsText(rawBlock)
            entries.remove(cleanThread)
            entries[cleanThread] = scrubbed
            trimLocked()
            _linesFlow.value = entries.values.toList().asReversed()
        }
    }

    fun recordWorkspaceThreads(threads: List<ThreadSummary>) {
        synchronized(lock) {
            val passiveBudget = (MAX_TRACKED_THREADS - telemetryByThread.size).coerceAtLeast(0)
            if (passiveBudget == 0) return
            var added = 0
            for (thread in threads) {
                if (added >= passiveBudget) break
                if (telemetryByThread.containsKey(thread.id)) continue
                val env = thread.environmentId.ifBlank { "local" }
                val status = when {
                    thread.isRunning -> "running"
                    thread.isArchived -> "archived"
                    else -> "idle"
                }
                val scrubbed = RustWave2SettingsAdapter.redactDiagnosticsText(
                    "thread=${thread.id} env=$env state=$status unread=${thread.unreadCount} updatedMs=${thread.updatedEpochMs}",
                )
                entries.remove(thread.id)
                entries[thread.id] = scrubbed
                added++
            }
            trimLocked()
            _linesFlow.value = entries.values.toList().asReversed()
        }
    }

    private fun trimLocked() {
        while (entries.size > MAX_TRACKED_THREADS) {
            val passiveOldest = entries.keys.firstOrNull { it !in telemetryByThread }
            val oldest = passiveOldest ?: entries.keys.firstOrNull() ?: break
            entries.remove(oldest)
            telemetryByThread.remove(oldest)
        }
        while (telemetryByThread.size > MAX_TRACKED_THREADS) {
            val oldest = telemetryByThread.keys.firstOrNull() ?: break
            telemetryByThread.remove(oldest)
        }
    }

    fun clear() {
        synchronized(lock) {
            entries.clear()
            telemetryByThread.clear()
            _linesFlow.value = emptyList()
        }
    }

    override fun lines(): List<String> = synchronized(lock) {
        entries.values.toList().asReversed()
    }
}

/** Copy constants matching RN SettingsDiagnosticsRouteScreen.tsx:117-196 and ThreadStreamsSection.tsx:40-44. */
object SettingsDiagnosticsCopy {
    const val TITLE = "Diagnostics"
    const val CRASHES_SECTION = "Crashes"
    const val THREAD_STREAMS_SECTION = "Thread streams"
    const val ACTIONS_SECTION = "Actions"
    const val READING_CRASH_LOG = "Reading crash log\u2026"
    const val CRASH_LOG_UNAVAILABLE_TITLE = "Crash log unavailable"
    const val CRASH_LOG_UNAVAILABLE_DETAIL = "The app's crash log could not be read."
    const val NO_CRASHES_TITLE = "No crashes recorded"
    const val THREAD_STREAMS_EMPTY = "Open a thread to see how its live updates arrive."
    const val COPY_CRASH_REPORT = "Copy crash report"
    const val COPY_STREAM_REPORT = "Copy stream report"
    const val COPIED = "Copied"
    /**
     * RN's footer (SettingsDiagnosticsRouteScreen.tsx:171-176) names the JavaScript error and component stack of
     * its report. The native report holds each crash's description from the system, so the copy says that.
     */
    const val FOOTER =
        "Paste the report into a GitHub issue. It contains the app version and the description the system recorded for each crash. A description can quote values from the app, so read it over before sharing. The stream report holds only ids, counts, reply lengths and times, never message text, and stays on this device until you paste it."

    /**
     * RN SettingsDiagnosticsRouteScreen.tsx:181-196, worded for a native app: RN counts JavaScript errors from
     * expo-updates and its fatal error file; Android reads the crashes, native crashes and ANRs the system recorded.
     */
    fun emptyCrashLogDetail(status: SettingsStartupCrashLogStatus): String = when (status) {
        SettingsStartupCrashLogStatus.DISABLED, SettingsStartupCrashLogStatus.KEPT ->
            "Nothing has closed the app in the last 7 days."
        SettingsStartupCrashLogStatus.UNREADABLE ->
            "The system crash history could not be read."
    }

    /** RN crash-log-model.ts:72-84, scrubbed through Rust `wire_redact_diagnostics_text`. */
    fun formatCrashReport(
        records: List<SettingsCrashRecord>,
        version: String,
        build: String,
    ): String {
        val header = "GOAT $version ($build)"
        if (records.isEmpty()) return "$header\nNo startup crashes recorded."
        val raw = buildString {
            append(header)
            records.forEach { record ->
                append("\n\n--- ")
                append(isoUtc(record.timestampMillis))
                append(" ---\n")
                append(record.detail)
            }
        }
        return RustWave2SettingsAdapter.redactDiagnosticsText(raw)
    }

    /** RN SettingsDiagnosticsRouteScreen.tsx:112, scrubbed through Rust `wire_redact_diagnostics_text`. */
    fun formatStreamReport(
        streamLines: List<String>,
        version: String,
        build: String,
        copiedAtIso: String,
    ): String {
        val body = if (streamLines.isEmpty()) "No active thread streams." else streamLines.joinToString("\n\n")
        return RustWave2SettingsAdapter.redactDiagnosticsText("GOAT $version ($build), copied $copiedAtIso\n\n$body")
    }

    /** Scrubs structured JSON diagnostics payloads through Rust `wire_redact_diagnostics_json`. */
    fun formatRedactedJsonReport(rawJson: String): String =
        RustWave2SettingsAdapter.redactDiagnosticsJson(rawJson)

    fun isoUtc(timestampMillis: Long): String {
        val format = SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss.SSS'Z'", Locale.US)
        format.timeZone = TimeZone.getTimeZone("UTC")
        return format.format(Date(timestampMillis))
    }
}

sealed interface SettingsDiagnosticsCrashState {
    data object Loading : SettingsDiagnosticsCrashState
    data object Unavailable : SettingsDiagnosticsCrashState
    data class Empty(val detail: String) : SettingsDiagnosticsCrashState
    data class Records(val records: List<SettingsCrashRecord>) : SettingsDiagnosticsCrashState
}

data class SettingsDiagnosticsUiState(
    val crashState: SettingsDiagnosticsCrashState = SettingsDiagnosticsCrashState.Loading,
    val showsThreadStreams: Boolean = false,
    val streamLines: List<String> = emptyList(),
    val crashCopied: Boolean = false,
    val streamCopied: Boolean = false,
) {
    val streamCount: Int
        get() = streamLines.size

    /** RN disables Copy crash report only while the log loads (SettingsDiagnosticsRouteScreen.tsx:160). */
    val canCopyCrashReport: Boolean
        get() = crashState !is SettingsDiagnosticsCrashState.Loading

    /** RN never disables Copy stream report (SettingsDiagnosticsRouteScreen.tsx:164-168). */
    val canCopyStreamReport: Boolean
        get() = showsThreadStreams

    val copyCrashLabel: String
        get() = if (crashCopied) SettingsDiagnosticsCopy.COPIED else SettingsDiagnosticsCopy.COPY_CRASH_REPORT

    val copyStreamLabel: String
        get() = if (streamCopied) SettingsDiagnosticsCopy.COPIED else SettingsDiagnosticsCopy.COPY_STREAM_REPORT
}

/**
 * State holder for [SettingsDiagnosticsScreen] (RN SettingsDiagnosticsRouteScreen.tsx:95-179). Both reports are
 * built on this device when copied. A null [crashes] source is the unavailable state; a failed read is too, and
 * neither blocks the stream report.
 */
class SettingsDiagnosticsViewModel(
    private val crashes: SettingsCrashLogSource?,
    private val streams: SettingsStreamDiagnosticsSource? = null,
    private val version: String = "0.0.0",
    private val build: String = "dev",
    private val clock: () -> Long = System::currentTimeMillis,
) : ViewModel() {
    private val state = MutableStateFlow(
        SettingsDiagnosticsUiState(
            crashState = if (crashes == null) SettingsDiagnosticsCrashState.Unavailable else SettingsDiagnosticsCrashState.Loading,
            showsThreadStreams = streams != null,
            streamLines = streams?.lines().orEmpty(),
        ),
    )
    val uiState: StateFlow<SettingsDiagnosticsUiState> = state.asStateFlow()
    private var records: List<SettingsCrashRecord> = emptyList()
    private var loadGeneration = 0
    private var streamObserverJob: Job? = null

    /** Each visit re-reads the log (RN crashLogAtom is not kept alive). */
    fun load() {
        refreshStreams()
        val observable = streams as? ObservableSettingsStreamDiagnosticsSource
        if (observable != null && streamObserverJob == null) {
            streamObserverJob = viewModelScope.launch {
                observable.linesFlow.collect { latest ->
                    state.update { it.copy(streamLines = latest) }
                }
            }
        }
        val source = crashes ?: return
        val generation = ++loadGeneration
        state.update { it.copy(crashState = SettingsDiagnosticsCrashState.Loading, crashCopied = false, streamCopied = false) }
        viewModelScope.launch {
            val snapshot = try {
                source.load(clock())
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Exception) {
                SettingsCrashLogSnapshot(startupLog = SettingsStartupCrashLogStatus.UNREADABLE, recordedLog = false)
            }
            if (generation != loadGeneration) return@launch
            records = snapshot.records
            state.update { it.copy(crashState = crashStateOf(snapshot)) }
        }
    }

    fun refreshStreams() {
        val source = streams ?: return
        state.update { it.copy(streamLines = source.lines()) }
    }

    /** Copies the crash report through [copyText] and flips the row label to "Copied" on success. */
    fun copyCrashReport(copyText: (String) -> Boolean): Boolean {
        if (!state.value.canCopyCrashReport) return false
        val copied = copyText(SettingsDiagnosticsCopy.formatCrashReport(records, version, build))
        if (copied) state.update { it.copy(crashCopied = true) }
        return copied
    }

    /** Copies the thread stream report, read at the moment of copying, and flips its label on success. */
    fun copyStreamReport(copyText: (String) -> Boolean): Boolean {
        val source = streams ?: return false
        val report = SettingsDiagnosticsCopy.formatStreamReport(
            streamLines = source.lines(),
            version = version,
            build = build,
            copiedAtIso = SettingsDiagnosticsCopy.isoUtc(clock()),
        )
        val copied = copyText(report)
        if (copied) state.update { it.copy(streamCopied = true) }
        return copied
    }

    override fun onCleared() {
        streamObserverJob?.cancel()
        streamObserverJob = null
        super.onCleared()
    }

    private fun crashStateOf(snapshot: SettingsCrashLogSnapshot): SettingsDiagnosticsCrashState = when {
        snapshot.records.isEmpty() && !snapshot.recordedLog -> SettingsDiagnosticsCrashState.Unavailable
        snapshot.records.isEmpty() ->
            SettingsDiagnosticsCrashState.Empty(SettingsDiagnosticsCopy.emptyCrashLogDetail(snapshot.startupLog))
        else -> SettingsDiagnosticsCrashState.Records(snapshot.records)
    }
}
