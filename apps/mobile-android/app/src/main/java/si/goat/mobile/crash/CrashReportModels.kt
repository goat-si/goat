package si.goat.mobile.crash

import org.json.JSONObject

/**
 * Classification of a locally captured crash or abnormal process exit.
 *
 * Uses explicit [wireName] strings so serialization remains stable under R8/ProGuard shrinking
 * without requiring enum keep rules in `proguard-rules.pro`.
 */
enum class CrashKind(val wireName: String) {
    UNCAUGHT_EXCEPTION("uncaught_exception"),
    PROCESS_EXIT_CRASH("process_exit_crash"),
    NATIVE_CRASH("native_crash"),
    ANR("anr"),
    LOW_MEMORY_KILL("low_memory_kill"),
    ;

    companion object {
        fun fromWireName(raw: String?): CrashKind? = when (raw) {
            UNCAUGHT_EXCEPTION.wireName -> UNCAUGHT_EXCEPTION
            PROCESS_EXIT_CRASH.wireName -> PROCESS_EXIT_CRASH
            NATIVE_CRASH.wireName -> NATIVE_CRASH
            ANR.wireName -> ANR
            LOW_MEMORY_KILL.wireName -> LOW_MEMORY_KILL
            else -> null
        }
    }
}

/**
 * Bounded resource budgets for zero-SDK crash capture and atomic local storage.
 */
data class CrashCaptureConfig(
    val maxReports: Int = DEFAULT_MAX_REPORTS,
    val maxReportBytes: Int = DEFAULT_MAX_REPORT_BYTES,
    val maxStackFrames: Int = DEFAULT_MAX_STACK_FRAMES,
    val maxCauseDepth: Int = DEFAULT_MAX_CAUSE_DEPTH,
    val maxSuppressedPerNode: Int = DEFAULT_MAX_SUPPRESSED_PER_NODE,
    val maxTotalThrowableNodes: Int = DEFAULT_MAX_TOTAL_THROWABLE_NODES,
    val maxRawMessageChars: Int = DEFAULT_MAX_RAW_MESSAGE_CHARS,
    val maxRawStackChars: Int = DEFAULT_MAX_RAW_STACK_CHARS,
    val maxExitReasonsToQuery: Int = DEFAULT_MAX_EXIT_REASONS,
    val maxTraceBytes: Int = DEFAULT_MAX_TRACE_BYTES,
    val maxDirScanEntries: Int = DEFAULT_MAX_DIR_SCAN_ENTRIES,
    val crashLockTimeoutMs: Long = DEFAULT_CRASH_LOCK_TIMEOUT_MS,
) {
    init {
        require(maxReports in 1..25) { "maxReports must be in 1..25" }
        require(maxReportBytes in 2048..(256 * 1024)) { "maxReportBytes must be in 2048..262144" }
    }

    companion object {
        const val DEFAULT_MAX_REPORTS: Int = 5
        const val DEFAULT_MAX_REPORT_BYTES: Int = 64 * 1024
        const val DEFAULT_MAX_STACK_FRAMES: Int = 64
        const val DEFAULT_MAX_CAUSE_DEPTH: Int = 8
        const val DEFAULT_MAX_SUPPRESSED_PER_NODE: Int = 4
        const val DEFAULT_MAX_TOTAL_THROWABLE_NODES: Int = 16
        const val DEFAULT_MAX_RAW_MESSAGE_CHARS: Int = 32 * 1024
        const val DEFAULT_MAX_RAW_STACK_CHARS: Int = 48 * 1024
        const val DEFAULT_MAX_EXIT_REASONS: Int = 32
        const val DEFAULT_MAX_TRACE_BYTES: Int = 16 * 1024
        const val DEFAULT_MAX_DIR_SCAN_ENTRIES: Int = 128
        const val DEFAULT_CRASH_LOCK_TIMEOUT_MS: Long = 500L
    }
}

/**
 * Metadata-only summary returned by [CrashCaptureManager.listPendingReports] so callers can inspect
 * pending local reports without bypassing the opt-in gate for full crash payloads.
 */
data class CrashReportSummary(
    val id: String,
    val timestampMs: Long,
    val kind: CrashKind,
    val threadName: String,
    val exceptionClass: String,
    val appVersion: String,
    val appBuild: String,
    val processExitReason: Int? = null,
    val truncated: Boolean = false,
)

/**
 * Redacted, bounded crash report persisted atomically as JSON under app-private no-backup storage.
 */
data class CrashReport(
    val schemaVersion: Int = CURRENT_SCHEMA_VERSION,
    val id: String,
    val timestampMs: Long,
    val kind: CrashKind,
    val threadName: String,
    val exceptionClass: String,
    val message: String,
    val stackTrace: String,
    val appVersion: String,
    val appBuild: String,
    val processExitReason: Int? = null,
    val truncated: Boolean = false,
) {
    fun toSummary(): CrashReportSummary = CrashReportSummary(
        id = id,
        timestampMs = timestampMs,
        kind = kind,
        threadName = threadName,
        exceptionClass = exceptionClass,
        appVersion = appVersion,
        appBuild = appBuild,
        processExitReason = processExitReason,
        truncated = truncated,
    )

    fun toJsonString(): String {
        val obj = JSONObject()
        obj.put(KEY_SCHEMA_VERSION, schemaVersion)
        obj.put(KEY_ID, id)
        obj.put(KEY_TIMESTAMP_MS, timestampMs)
        obj.put(KEY_KIND, kind.wireName)
        obj.put(KEY_THREAD_NAME, threadName)
        obj.put(KEY_EXCEPTION_CLASS, exceptionClass)
        obj.put(KEY_MESSAGE, message)
        obj.put(KEY_STACK_TRACE, stackTrace)
        obj.put(KEY_APP_VERSION, appVersion)
        obj.put(KEY_APP_BUILD, appBuild)
        if (processExitReason != null) {
            obj.put(KEY_PROCESS_EXIT_REASON, processExitReason)
        }
        obj.put(KEY_TRUNCATED, truncated)
        return obj.toString()
    }

    companion object {
        const val CURRENT_SCHEMA_VERSION: Int = 1

        private const val KEY_SCHEMA_VERSION = "schemaVersion"
        private const val KEY_ID = "id"
        private const val KEY_TIMESTAMP_MS = "timestampMs"
        private const val KEY_KIND = "kind"
        private const val KEY_THREAD_NAME = "threadName"
        private const val KEY_EXCEPTION_CLASS = "exceptionClass"
        private const val KEY_MESSAGE = "message"
        private const val KEY_STACK_TRACE = "stackTrace"
        private const val KEY_APP_VERSION = "appVersion"
        private const val KEY_APP_BUILD = "appBuild"
        private const val KEY_PROCESS_EXIT_REASON = "processExitReason"
        private const val KEY_TRUNCATED = "truncated"

        private val VALID_ID_REGEX = Regex("^[A-Za-z0-9_-]{1,64}$")

        fun isValidReportId(id: String): Boolean = VALID_ID_REGEX.matches(id)

        fun fromJsonString(raw: String): CrashReport? = runCatching {
            val obj = JSONObject(raw)
            val schemaVersion = obj.optInt(KEY_SCHEMA_VERSION, -1)
            if (schemaVersion != CURRENT_SCHEMA_VERSION) return null
            val id = readRequiredString(obj, KEY_ID) ?: return null
            if (!isValidReportId(id)) return null
            if (!obj.has(KEY_TIMESTAMP_MS) || obj.isNull(KEY_TIMESTAMP_MS)) return null
            val timestampMs = obj.getLong(KEY_TIMESTAMP_MS)
            val kind = CrashKind.fromWireName(readRequiredString(obj, KEY_KIND)) ?: return null
            val threadName = readOptionalString(obj, KEY_THREAD_NAME)
            val exceptionClass = readRequiredString(obj, KEY_EXCEPTION_CLASS) ?: return null
            val message = readOptionalString(obj, KEY_MESSAGE)
            val stackTrace = readOptionalString(obj, KEY_STACK_TRACE)
            val appVersion = readOptionalString(obj, KEY_APP_VERSION)
            val appBuild = readOptionalString(obj, KEY_APP_BUILD)
            val exitReason = if (obj.has(KEY_PROCESS_EXIT_REASON) && !obj.isNull(KEY_PROCESS_EXIT_REASON)) {
                obj.getInt(KEY_PROCESS_EXIT_REASON)
            } else {
                null
            }
            val truncated = obj.optBoolean(KEY_TRUNCATED, false)
            CrashReport(
                schemaVersion = schemaVersion,
                id = id,
                timestampMs = timestampMs,
                kind = kind,
                threadName = threadName,
                exceptionClass = exceptionClass,
                message = message,
                stackTrace = stackTrace,
                appVersion = appVersion,
                appBuild = appBuild,
                processExitReason = exitReason,
                truncated = truncated,
            )
        }.getOrNull()

        /**
         * Ensures the serialized UTF-8 JSON representation fits strictly within [maxBytes],
         * deterministically truncating [stackTrace], then [message], then long metadata fields
         * without splitting UTF-16 surrogate pairs, and setting `truncated = true`.
         */
        fun enforceByteBudget(report: CrashReport, maxBytes: Int): Pair<CrashReport, ByteArray> {
            var current = report
            var bytes = current.toJsonString().toByteArray(Charsets.UTF_8)
            if (bytes.size <= maxBytes) {
                return current to bytes
            }

            current = current.copy(truncated = true)
            bytes = current.toJsonString().toByteArray(Charsets.UTF_8)
            if (bytes.size <= maxBytes) {
                return current to bytes
            }

            // 1. Shrink stackTrace via binary search over UTF-8 byte budget so JSON escaping overhead is accounted for.
            if (current.stackTrace.isNotEmpty()) {
                val baseNoStack = current.copy(stackTrace = "")
                val baseBytes = baseNoStack.toJsonString().toByteArray(Charsets.UTF_8).size
                if (baseBytes >= maxBytes) {
                    current = baseNoStack
                } else {
                    val fittedStack = fitStringFieldToBudget(
                        value = current.stackTrace,
                        suffix = "\n...[truncated]",
                        maxTotalBytes = maxBytes,
                    ) { candidate ->
                        current.copy(stackTrace = candidate).toJsonString().toByteArray(Charsets.UTF_8).size
                    }
                    current = current.copy(stackTrace = fittedStack)
                }
                bytes = current.toJsonString().toByteArray(Charsets.UTF_8)
                if (bytes.size <= maxBytes) return current to bytes
            }

            // 2. Shrink message if still over budget.
            if (current.message.isNotEmpty()) {
                val baseNoMsg = current.copy(message = "")
                val baseBytes = baseNoMsg.toJsonString().toByteArray(Charsets.UTF_8).size
                if (baseBytes >= maxBytes) {
                    current = baseNoMsg
                } else {
                    val fittedMsg = fitStringFieldToBudget(
                        value = current.message,
                        suffix = "...[truncated]",
                        maxTotalBytes = maxBytes,
                    ) { candidate ->
                        current.copy(message = candidate).toJsonString().toByteArray(Charsets.UTF_8).size
                    }
                    current = current.copy(message = fittedMsg)
                }
                bytes = current.toJsonString().toByteArray(Charsets.UTF_8)
                if (bytes.size <= maxBytes) return current to bytes
            }

            // 3. Final fallback: bound long metadata fields (threadName, exceptionClass).
            current = current.copy(
                threadName = CrashRedactor.truncateUtf8Safely(current.threadName, 128),
                exceptionClass = CrashRedactor.truncateUtf8Safely(current.exceptionClass, 256),
                appVersion = CrashRedactor.truncateUtf8Safely(current.appVersion, 64),
                appBuild = CrashRedactor.truncateUtf8Safely(current.appBuild, 64),
            )
            bytes = current.toJsonString().toByteArray(Charsets.UTF_8)
            return current to bytes
        }

        private fun fitStringFieldToBudget(
            value: String,
            suffix: String,
            maxTotalBytes: Int,
            measureTotalBytes: (String) -> Int,
        ): String {
            val rawBytes = value.toByteArray(Charsets.UTF_8).size
            var low = 0
            var high = rawBytes
            var best = ""
            while (low <= high) {
                val mid = (low + high) ushr 1
                val prefix = CrashRedactor.truncateUtf8Safely(value, mid)
                val candidate = if (mid == 0) "" else prefix + suffix
                if (measureTotalBytes(candidate) <= maxTotalBytes) {
                    best = candidate
                    low = mid + 1
                } else {
                    high = mid - 1
                }
            }
            return best
        }

        private fun readRequiredString(obj: JSONObject, key: String): String? {
            if (!obj.has(key) || obj.isNull(key)) return null
            val raw = obj.opt(key) as? String ?: return null
            return raw.takeIf { it.isNotEmpty() }
        }

        private fun readOptionalString(obj: JSONObject, key: String): String {
            if (!obj.has(key) || obj.isNull(key)) return ""
            return (obj.opt(key) as? String).orEmpty()
        }
    }
}

/**
 * Explicit outcome of [CrashCaptureManager.exportRedactedReport].
 */
sealed interface CrashExportResult {
    /** Crash report export is disabled until the user explicitly opts in. */
    data object OptInRequired : CrashExportResult

    /** Requested report ID does not exist or failed strict ID validation. */
    data object NotFound : CrashExportResult

    /** Opt-in verified and report re-redacted for safe external export. */
    data class Exported(
        val report: CrashReport,
        val redactedJson: String,
    ) : CrashExportResult
}
