package si.goat.mobile.features.settings.diagnostics

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Context
import android.content.SharedPreferences
import android.os.Build
import androidx.annotation.RequiresApi
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.BuildConfig
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.crash.CrashCaptureManager
import si.goat.mobile.crash.CrashExportResult
import si.goat.mobile.crash.CrashKind
import si.goat.mobile.crash.CrashRedactor
import si.goat.mobile.crash.SharedPreferencesCrashOptInStore
import si.goat.mobile.features.settings.RustWave2SettingsAdapter
import java.text.DateFormat
import java.util.Date
import java.util.Locale
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.abs

/** RN keeps seven days of crash logs (SettingsDiagnosticsRouteScreen.tsx:31-32, expo-updates retention). */
internal const val CRASH_LOG_WINDOW_MILLIS: Long = 7L * 24 * 60 * 60 * 1000
private const val EXIT_DEDUPE_WINDOW_MILLIS: Long = 10_000L
private const val MAX_DIAGNOSTICS_STACK_FRAMES: Int = 16

/** One exit the system recorded for this app, in the fields the crash log needs. */
internal data class SettingsExitRecord(
    val timestampMillis: Long,
    val kind: SettingsExitKind,
    val description: String?,
)

internal enum class SettingsExitKind(val label: String) {
    CRASH("App crashed"),
    NATIVE_CRASH("Native crash"),
    NOT_RESPONDING("App not responding"),
}

/**
 * Persistence contract for the monotonic diagnostics clear cutoff used to hide OS-managed
 * `ApplicationExitInfo` records at or before the last user clear action.
 */
interface DiagnosticsClearCutoffStore {
    fun read(): Long
    fun write(timestampMillis: Long)
}

/** In-memory [DiagnosticsClearCutoffStore] for deterministic unit tests. */
class InMemoryDiagnosticsClearCutoffStore(initialCutoffMillis: Long = 0L) : DiagnosticsClearCutoffStore {
    private val cutoff = AtomicLong(initialCutoffMillis)

    override fun read(): Long = cutoff.get()

    override fun write(timestampMillis: Long) {
        cutoff.accumulateAndGet(timestampMillis) { prev, next -> maxOf(prev, next) }
    }
}

/**
 * Lazy [SharedPreferences]-backed [DiagnosticsClearCutoffStore] sharing
 * `si.goat.mobile.crash_capture` (already excluded from Auto Backup & D2D transfer).
 * Construction performs zero main-thread disk I/O.
 */
class SharedPreferencesDiagnosticsClearCutoffStore(
    context: Context,
    prefsName: String = SharedPreferencesCrashOptInStore.PREFS_NAME,
) : DiagnosticsClearCutoffStore {
    private val appContext = context.applicationContext
    private val prefs: SharedPreferences by lazy {
        appContext.getSharedPreferences(prefsName, Context.MODE_PRIVATE)
    }

    override fun read(): Long = runCatching {
        prefs.getLong(KEY_DIAGNOSTICS_CLEARED_AT_MS, 0L)
    }.getOrDefault(0L)

    override fun write(timestampMillis: Long) {
        runCatching {
            val next = maxOf(read(), timestampMillis)
            prefs.edit().putLong(KEY_DIAGNOSTICS_CLEARED_AT_MS, next).apply()
        }
    }

    companion object {
        private const val KEY_DIAGNOSTICS_CLEARED_AT_MS = "diagnostics_crash_log_cleared_at_ms"
    }
}

/**
 * The crash log of this app on Android: the exits the system recorded as crashes, native crashes or ANRs in the
 * last seven days, newest first (ActivityManager.getHistoricalProcessExitReasons, API 30). It plays the part of
 * RN's expo-updates log plus fatal error file, so launch crashes are always kept. Before API 30 the history
 * cannot be read and the page shows "Crash log unavailable".
 */
class AndroidExitInfoCrashLogSource(private val context: Context) : SettingsCrashLogSource {
    override suspend fun load(nowMillis: Long): SettingsCrashLogSnapshot = withContext(Dispatchers.IO) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return@withContext UNREADABLE
        val exits = readExits() ?: return@withContext UNREADABLE
        settingsCrashLogOf(exits, nowMillis)
    }

    @RequiresApi(Build.VERSION_CODES.R)
    private fun readExits(): List<SettingsExitRecord>? {
        val manager = context.getSystemService(ActivityManager::class.java) ?: return null
        val infos = runCatching { manager.getHistoricalProcessExitReasons(context.packageName, 0, 0) }.getOrNull()
            ?: return null
        return infos.mapNotNull { info ->
            val kind = when (info.reason) {
                ApplicationExitInfo.REASON_CRASH -> SettingsExitKind.CRASH
                ApplicationExitInfo.REASON_CRASH_NATIVE -> SettingsExitKind.NATIVE_CRASH
                ApplicationExitInfo.REASON_ANR -> SettingsExitKind.NOT_RESPONDING
                else -> null
            } ?: return@mapNotNull null
            SettingsExitRecord(info.timestamp, kind, info.description)
        }
    }

    private companion object {
        val UNREADABLE = SettingsCrashLogSnapshot(startupLog = SettingsStartupCrashLogStatus.KEPT, recordedLog = false)
    }
}

/**
 * Reads locally captured crash reports from [CrashCaptureManager] (`noBackupFilesDir/crash-reports`)
 * strictly off the main thread, respecting its opt-in gate:
 * - Opt-in OFF (default): exposes redacted metadata-only summaries from [CrashCaptureManager.listPendingReports]
 *   without leaking raw crash messages or stack traces.
 * - Opt-in ON: enriches each record via [CrashCaptureManager.exportRedactedReport] with re-redacted
 *   message and stack frames.
 */
class CrashCaptureManagerCrashLogSource(
    private val manager: CrashCaptureManager,
    private val localeProvider: () -> Locale = Locale::getDefault,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) : SettingsCrashLogSource {
    override suspend fun load(nowMillis: Long): SettingsCrashLogSnapshot = withContext(ioDispatcher) {
        val summaries = runCatching { manager.listPendingReports() }.getOrElse { err ->
            if (err is CancellationException) throw err
            return@withContext SettingsCrashLogSnapshot(
                startupLog = SettingsStartupCrashLogStatus.UNREADABLE,
                recordedLog = false,
            )
        }
        val formatter = DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT, localeProvider())
        val records = summaries
            .filter { nowMillis - it.timestampMs in 0..CRASH_LOG_WINDOW_MILLIS }
            .sortedByDescending { it.timestampMs }
            .map { summary ->
                val kindLabel = crashKindLabel(summary.kind)
                val exported = runCatching { manager.exportRedactedReport(summary.id) }.getOrNull()
                if (exported is CrashExportResult.Exported) {
                    val report = exported.report
                    val safeClass = redactCrashDisplayText(report.exceptionClass.trim())
                    val safeMessage = redactCrashDisplayText(report.message.trim())
                    val headline = when {
                        safeClass.isNotEmpty() && safeMessage.isNotEmpty() -> "$safeClass: $safeMessage"
                        safeClass.isNotEmpty() -> safeClass
                        safeMessage.isNotEmpty() -> safeMessage
                        else -> kindLabel
                    }
                    val frames = report.stackTrace
                        .lineSequence()
                        .map { it.trim() }
                        .filter { it.isNotEmpty() }
                        .take(MAX_DIAGNOSTICS_STACK_FRAMES)
                        .map(::redactCrashDisplayText)
                        .toList()
                    val detail = buildString {
                        append(if (headline == kindLabel) headline else "$kindLabel: $headline")
                        if (frames.isNotEmpty()) {
                            append('\n')
                            append(frames.joinToString("\n"))
                        }
                    }
                    SettingsCrashRecord(
                        timestampMillis = report.timestampMs,
                        timestampLabel = formatter.format(Date(report.timestampMs)),
                        description = headline,
                        frames = frames,
                        detail = detail,
                    )
                } else {
                    val safeClass = redactCrashDisplayText(summary.exceptionClass.trim())
                    val safeThread = redactCrashDisplayText(summary.threadName.trim())
                    val headline = buildString {
                        append(safeClass.ifEmpty { kindLabel })
                        if (safeThread.isNotEmpty() && safeThread != "process-exit") {
                            append(" (thread=")
                            append(safeThread)
                            append(')')
                        }
                    }
                    SettingsCrashRecord(
                        timestampMillis = summary.timestampMs,
                        timestampLabel = formatter.format(Date(summary.timestampMs)),
                        description = headline,
                        frames = emptyList(),
                        detail = if (headline == kindLabel) headline else "$kindLabel: $headline",
                    )
                }
            }
        SettingsCrashLogSnapshot(
            records = records,
            startupLog = SettingsStartupCrashLogStatus.KEPT,
            recordedLog = true,
        )
    }

    /** Clears all locally persisted crash reports in [CrashCaptureManager]. */
    suspend fun clear(): Int = withContext(ioDispatcher) {
        runCatching { manager.clearAllReports() }.getOrDefault(0)
    }
}

/**
 * Composite diagnostics crash log source combining [CrashCaptureManagerCrashLogSource] (uncaught
 * JVM exceptions + collected exits across all API levels) with [AndroidExitInfoCrashLogSource]
 * (API 30+ OS exit history), providing cross-source deduplication, redaction parity, and clear parity.
 */
class CompositeSettingsCrashLogSource(
    private val capturedSource: CrashCaptureManagerCrashLogSource?,
    private val exitInfoSource: SettingsCrashLogSource?,
    private val clearCutoffStore: DiagnosticsClearCutoffStore = InMemoryDiagnosticsClearCutoffStore(),
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) : SettingsCrashLogSource {

    override suspend fun load(nowMillis: Long): SettingsCrashLogSnapshot = withContext(ioDispatcher) {
        val capturedSnapshot = capturedSource?.let { source ->
            try {
                source.load(nowMillis)
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Throwable) {
                null
            }
        }
        val exitSnapshot = exitInfoSource?.let { source ->
            try {
                source.load(nowMillis)
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Throwable) {
                null
            }
        }

        val capturedReadable = capturedSnapshot?.recordedLog == true
        val exitReadable = exitSnapshot?.recordedLog == true
        val clearCutoffMillis = runCatching { clearCutoffStore.read() }.getOrDefault(0L)

        val capturedRecords = capturedSnapshot?.records
            .orEmpty()
            .filter { nowMillis - it.timestampMillis in 0..CRASH_LOG_WINDOW_MILLIS }
            .map(::redactCrashRecord)
        val exitRecords = exitSnapshot?.records
            .orEmpty()
            .filter { it.timestampMillis > clearCutoffMillis && (nowMillis - it.timestampMillis) in 0..CRASH_LOG_WINDOW_MILLIS }
            .map(::redactCrashRecord)

        val merged = mergeAndDedupeCrashRecords(capturedRecords, exitRecords)
        if (!capturedReadable && !exitReadable && merged.isEmpty()) {
            return@withContext SettingsCrashLogSnapshot(
                records = emptyList(),
                startupLog = SettingsStartupCrashLogStatus.UNREADABLE,
                recordedLog = false,
            )
        }
        val startupStatus = if (exitReadable) {
            exitSnapshot?.startupLog ?: SettingsStartupCrashLogStatus.KEPT
        } else {
            SettingsStartupCrashLogStatus.UNREADABLE
        }
        SettingsCrashLogSnapshot(
            records = merged,
            startupLog = startupStatus,
            recordedLog = true,
        )
    }

    /**
     * Full clear parity: physically deletes all locally captured reports in [CrashCaptureManager]
     * and advances the monotonic clear cutoff so OS-managed historical exits at or before
     * [nowMillis] do not reappear in Settings > Diagnostics.
     */
    suspend fun clear(nowMillis: Long = System.currentTimeMillis()): Int = withContext(ioDispatcher) {
        val clearedCaptured = capturedSource?.clear() ?: 0
        clearCutoffStore.write(nowMillis)
        clearedCaptured
    }

    companion object {
        /**
         * Builds the production composite crash log source wired to [GoatNativeApplication.crashCaptureManager]
         * alongside [AndroidExitInfoCrashLogSource] with zero reflection and zero main-thread disk I/O.
         */
        fun forContext(context: Context): CompositeSettingsCrashLogSource {
            val appContext = context.applicationContext
            val manager = (appContext as? GoatNativeApplication)?.crashCaptureManager
                ?: CrashCaptureManager.forContext(
                    context = appContext,
                    appVersion = BuildConfig.VERSION_NAME,
                    appBuild = BuildConfig.VERSION_CODE.toString(),
                )
            return CompositeSettingsCrashLogSource(
                capturedSource = CrashCaptureManagerCrashLogSource(manager),
                exitInfoSource = AndroidExitInfoCrashLogSource(appContext),
                clearCutoffStore = SharedPreferencesDiagnosticsClearCutoffStore(appContext),
            )
        }
    }
}

/** The crash log for [exits]: inside the seven-day window, newest first, redacted before display. */
internal fun settingsCrashLogOf(
    exits: List<SettingsExitRecord>,
    nowMillis: Long,
    locale: Locale = Locale.getDefault(),
): SettingsCrashLogSnapshot {
    val formatter = DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT, locale)
    val records = exits
        .filter { nowMillis - it.timestampMillis in 0..CRASH_LOG_WINDOW_MILLIS }
        .sortedByDescending { it.timestampMillis }
        .map { exit ->
            val rawDescription = exit.description?.trim()?.takeIf { it.isNotEmpty() }
            val description = rawDescription?.let(::redactCrashDisplayText)?.takeIf { it.isNotEmpty() }
                ?: exit.kind.label
            SettingsCrashRecord(
                timestampMillis = exit.timestampMillis,
                timestampLabel = formatter.format(Date(exit.timestampMillis)),
                description = description,
                detail = if (description == exit.kind.label) description else "${exit.kind.label}: $description",
            )
        }
    return SettingsCrashLogSnapshot(records = records, startupLog = SettingsStartupCrashLogStatus.KEPT, recordedLog = true)
}

private fun crashKindLabel(kind: CrashKind): String = when (kind) {
    CrashKind.UNCAUGHT_EXCEPTION -> "Uncaught exception"
    CrashKind.PROCESS_EXIT_CRASH -> SettingsExitKind.CRASH.label
    CrashKind.NATIVE_CRASH -> SettingsExitKind.NATIVE_CRASH.label
    CrashKind.ANR -> SettingsExitKind.NOT_RESPONDING.label
    CrashKind.LOW_MEMORY_KILL -> "Low memory kill"
}

internal fun redactCrashDisplayText(raw: String): String {
    if (raw.isEmpty()) return raw
    return RustWave2SettingsAdapter.redactDiagnosticsText(CrashRedactor.redactText(raw))
}

private fun redactCrashRecord(record: SettingsCrashRecord): SettingsCrashRecord = record.copy(
    description = redactCrashDisplayText(record.description),
    frames = record.frames.map(::redactCrashDisplayText),
    detail = redactCrashDisplayText(record.detail),
)

private fun inferCrashKindGroup(record: SettingsCrashRecord): String {
    val detail = record.detail
    return when {
        detail.startsWith(SettingsExitKind.NATIVE_CRASH.label) -> "native_crash"
        detail.startsWith(SettingsExitKind.NOT_RESPONDING.label) -> "anr"
        detail.startsWith("Low memory kill") -> "lmk"
        detail.startsWith("Uncaught exception") || detail.startsWith(SettingsExitKind.CRASH.label) -> "crash"
        else -> "unknown"
    }
}

private fun mergeAndDedupeCrashRecords(
    capturedRecords: List<SettingsCrashRecord>,
    exitRecords: List<SettingsCrashRecord>,
): List<SettingsCrashRecord> {
    if (exitRecords.isEmpty()) return capturedRecords.sortedByDescending { it.timestampMillis }
    if (capturedRecords.isEmpty()) return exitRecords.sortedByDescending { it.timestampMillis }

    val capturedWithKinds = capturedRecords.map { it to inferCrashKindGroup(it) }
    val result = ArrayList<SettingsCrashRecord>(capturedRecords.size + exitRecords.size)
    result.addAll(capturedRecords)

    for (exit in exitRecords) {
        val exitKind = inferCrashKindGroup(exit)
        val duplicated = capturedWithKinds.any { (captured, capturedKind) ->
            val exactSameTs = captured.timestampMillis == exit.timestampMillis
            val sameDescription = captured.description == exit.description
            val compatibleExact = exactSameTs && (capturedKind == exitKind || exitKind == "unknown" || sameDescription)
            val crashWindowDuplicate = capturedKind == "crash" &&
                exitKind == "crash" &&
                abs(captured.timestampMillis - exit.timestampMillis) <= EXIT_DEDUPE_WINDOW_MILLIS
            compatibleExact || crashWindowDuplicate
        }
        if (!duplicated) {
            result.add(exit)
        }
    }
    return result.sortedByDescending { it.timestampMillis }
}
