package si.goat.mobile.crash

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Context
import android.os.Build
import androidx.annotation.RequiresApi
import java.io.ByteArrayOutputStream
import java.io.InputStream
import kotlin.math.abs

/**
 * Stable integer constants matching `android.app.ApplicationExitInfo.REASON_*` so pure JVM logic
 * and unit tests remain decoupled from API 30+ framework classes.
 */
object ProcessExitReasons {
    const val EXIT_SELF: Int = 1
    const val LOW_MEMORY: Int = 3
    const val CRASH: Int = 4
    const val CRASH_NATIVE: Int = 5
    const val ANR: Int = 6
}

/**
 * Stable integer constants matching `android.app.ActivityManager.RunningAppProcessInfo.IMPORTANCE_*`.
 */
object ProcessExitImportance {
    const val FOREGROUND: Int = 100
    const val VISIBLE: Int = 200
    const val CACHED: Int = 400
}

/**
 * Platform-neutral snapshot of a historical process exit record from API 30+ `ApplicationExitInfo`.
 */
data class HistoricalProcessExit(
    val timestampMs: Long,
    val reason: Int,
    val pid: Int,
    val importance: Int,
    val description: String?,
    val traceExcerpt: String?,
    val binaryTraceBytes: Int? = null,
    val processName: String? = null,
) {
    fun fingerprint(): String = "$timestampMs:$pid:$reason"
}

/**
 * Abstraction over `ActivityManager.getHistoricalProcessExitReasons` for testability and API < 30 gating.
 */
fun interface ProcessExitReasonProvider {
    fun readRecentExits(maxNum: Int): List<HistoricalProcessExit>
}

/**
 * Android API 30+ [ProcessExitReasonProvider]. Returns an empty list cleanly below API 30 or on
 * any platform error, and bounds `traceInputStream` reads strictly to [maxTraceBytes].
 */
class AndroidProcessExitReasonProvider(
    context: Context,
    private val maxTraceBytes: Int = CrashCaptureConfig.DEFAULT_MAX_TRACE_BYTES,
) : ProcessExitReasonProvider {
    private val appContext = context.applicationContext

    override fun readRecentExits(maxNum: Int): List<HistoricalProcessExit> {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return emptyList()
        return Api30ExitInfoReader.read(appContext, maxNum.coerceIn(1, 64), maxTraceBytes)
    }

    @RequiresApi(Build.VERSION_CODES.R)
    private object Api30ExitInfoReader {
        fun read(context: Context, maxNum: Int, maxTraceBytes: Int): List<HistoricalProcessExit> {
            val manager = runCatching {
                context.getSystemService(ActivityManager::class.java)
            }.getOrNull() ?: return emptyList()
            val infos = runCatching {
                manager.getHistoricalProcessExitReasons(context.packageName, 0, maxNum)
            }.getOrNull() ?: return emptyList()

            return infos.mapNotNull { info ->
                runCatching { convert(info, maxTraceBytes) }.getOrNull()
            }
        }

        private fun convert(info: ApplicationExitInfo, maxTraceBytes: Int): HistoricalProcessExit {
            val traceResult = readBoundedTrace(info, maxTraceBytes)
            return HistoricalProcessExit(
                timestampMs = info.timestamp,
                reason = info.reason,
                pid = info.pid,
                importance = info.importance,
                description = info.description,
                traceExcerpt = traceResult.text,
                binaryTraceBytes = traceResult.binaryBytes,
                processName = info.processName,
            )
        }

        private fun readBoundedTrace(info: ApplicationExitInfo, maxTraceBytes: Int): TraceReadResult {
            val stream = runCatching { info.traceInputStream }.getOrNull() ?: return TraceReadResult(null, null)
            return readBoundedTraceStream(stream, maxTraceBytes)
        }
    }

    internal data class TraceReadResult(val text: String?, val binaryBytes: Int?)

    companion object {
        /**
         * Reads at most [maxTraceBytes] from [stream] without calling `readBytes()` / `readText()`,
         * detecting binary Android 12+ protobuf tombstones (NUL bytes or high control-character ratio).
         */
        internal fun readBoundedTraceStream(stream: InputStream, maxTraceBytes: Int): TraceReadResult {
            val bytes = runCatching {
                stream.use { input ->
                    val out = ByteArrayOutputStream(minOf(maxTraceBytes, 4096))
                    val buffer = ByteArray(2048)
                    var total = 0
                    while (total < maxTraceBytes) {
                        val toRead = minOf(buffer.size, maxTraceBytes - total)
                        val count = input.read(buffer, 0, toRead)
                        if (count <= 0) break
                        out.write(buffer, 0, count)
                        total += count
                    }
                    out.toByteArray()
                }
            }.getOrNull() ?: return TraceReadResult(null, null)

            if (bytes.isEmpty()) return TraceReadResult(null, null)
            return if (looksLikeBinaryTrace(bytes)) {
                TraceReadResult(text = null, binaryBytes = bytes.size)
            } else {
                TraceReadResult(text = String(bytes, Charsets.UTF_8), binaryBytes = null)
            }
        }

        internal fun looksLikeBinaryTrace(bytes: ByteArray): Boolean {
            if (bytes.isEmpty()) return false
            var controlCount = 0
            for (b in bytes) {
                val u = b.toInt() and 0xFF
                if (u == 0) return true
                val isNonWhitespaceControl = (u < 0x09) || (u in 0x0E..0x1F) || (u == 0x7F)
                if (isNonWhitespaceControl) controlCount++
            }
            return controlCount * 100 / bytes.size > 15
        }
    }
}

/**
 * Collects historical abnormal process exits (native crash, ANR, foreground/visible LMK, process crash),
 * redacts all fields before disk write, deduplicates via [ExitWatermarkStore] and recent uncaught
 * exceptions, and persists into [AtomicBoundedCrashStore].
 */
class ProcessExitInfoCollector(
    private val provider: ProcessExitReasonProvider,
    private val store: AtomicBoundedCrashStore,
    private val watermarkStore: ExitWatermarkStore,
    private val appVersion: String,
    private val appBuild: String,
    private val config: CrashCaptureConfig = store.config,
) {
    /**
     * Collects new abnormal historical exits and returns the count of newly persisted reports.
     * Performs zero watermark or store disk I/O when no abnormal exits are present.
     */
    fun collectNewExits(): Int = runCatching {
        val rawExits = provider.readRecentExits(config.maxExitReasonsToQuery)
        val relevant = rawExits.filter(::isCapturableExit)
        if (relevant.isEmpty()) return 0

        val currentWatermark = watermarkStore.read()
        val unseen = relevant
            .filter { exit -> isNewerThanWatermark(exit, currentWatermark) }
            .sortedWith(compareBy<HistoricalProcessExit> { it.timestampMs }.thenBy { it.pid }.thenBy { it.reason })
            .takeLast(config.maxReports)

        if (unseen.isEmpty()) return 0

        val existingReports = store.listReports()
        val recentUncaughtTimestamps = existingReports
            .filter { it.kind == CrashKind.UNCAUGHT_EXCEPTION }
            .map { it.timestampMs }

        var watermark = currentWatermark
        var persistedCount = 0

        for (exit in unseen) {
            val kind = mapExitKind(exit.reason) ?: continue
            val isDuplicateOfUncaught = kind == CrashKind.PROCESS_EXIT_CRASH &&
                recentUncaughtTimestamps.any { ts -> abs(exit.timestampMs - ts) <= UNCAUGHT_DEDUPE_WINDOW_MS }

            if (isDuplicateOfUncaught) {
                watermark = advanceWatermark(watermark, exit)
                watermarkStore.write(watermark)
                continue
            }

            val report = buildRedactedReport(exit, kind)
            val saved = store.save(report)
            if (saved != null) {
                persistedCount++
                watermark = advanceWatermark(watermark, exit)
                watermarkStore.write(watermark)
            }
        }
        persistedCount
    }.getOrDefault(0)

    private fun isCapturableExit(exit: HistoricalProcessExit): Boolean = when (exit.reason) {
        ProcessExitReasons.CRASH,
        ProcessExitReasons.CRASH_NATIVE,
        ProcessExitReasons.ANR,
        -> true

        // Only capture foreground/visible LMKs so routine background kills never evict real crashes.
        ProcessExitReasons.LOW_MEMORY -> exit.importance <= ProcessExitImportance.VISIBLE
        else -> false
    }

    private fun mapExitKind(reason: Int): CrashKind? = when (reason) {
        ProcessExitReasons.CRASH -> CrashKind.PROCESS_EXIT_CRASH
        ProcessExitReasons.CRASH_NATIVE -> CrashKind.NATIVE_CRASH
        ProcessExitReasons.ANR -> CrashKind.ANR
        ProcessExitReasons.LOW_MEMORY -> CrashKind.LOW_MEMORY_KILL
        else -> null
    }

    private fun isNewerThanWatermark(exit: HistoricalProcessExit, watermark: ExitWatermark): Boolean {
        if (exit.timestampMs > watermark.lastTimestampMs) return true
        if (exit.timestampMs < watermark.lastTimestampMs) return false
        return exit.fingerprint() !in watermark.fingerprintsAtWatermark
    }

    private fun advanceWatermark(watermark: ExitWatermark, exit: HistoricalProcessExit): ExitWatermark =
        when {
            exit.timestampMs > watermark.lastTimestampMs ->
                ExitWatermark(
                    lastTimestampMs = exit.timestampMs,
                    fingerprintsAtWatermark = setOf(exit.fingerprint()),
                )

            exit.timestampMs == watermark.lastTimestampMs ->
                watermark.copy(fingerprintsAtWatermark = watermark.fingerprintsAtWatermark + exit.fingerprint())

            else -> watermark
        }

    private fun buildRedactedReport(exit: HistoricalProcessExit, kind: CrashKind): CrashReport {
        val safeDescription = CrashRedactor.redactText(exit.description.orEmpty().trim())
        val safeProcess = CrashRedactor.redactText(exit.processName.orEmpty().trim())
        val traceBody = when {
            exit.binaryTraceBytes != null -> "[binary native trace omitted: ${exit.binaryTraceBytes} bytes]"
            !exit.traceExcerpt.isNullOrBlank() -> CrashRedactor.redactText(exit.traceExcerpt)
            else -> ""
        }
        val combinedMessage = buildString {
            if (safeDescription.isNotEmpty()) {
                append(safeDescription)
            } else {
                append("Historical process exit: ${kind.wireName}")
            }
            if (safeProcess.isNotEmpty()) {
                append(" (process=")
                append(safeProcess)
                append(')')
            }
        }
        val reportId = "exit-${exit.timestampMs}-${exit.reason}-${abs(exit.pid)}"
        return CrashReport(
            id = reportId,
            timestampMs = exit.timestampMs,
            kind = kind,
            threadName = "process-exit",
            exceptionClass = "ApplicationExitInfo.${kind.wireName}",
            message = combinedMessage,
            stackTrace = traceBody,
            appVersion = appVersion,
            appBuild = appBuild,
            processExitReason = exit.reason,
            truncated = false,
        )
    }

    companion object {
        internal const val UNCAUGHT_DEDUPE_WINDOW_MS: Long = 10_000L
    }
}
