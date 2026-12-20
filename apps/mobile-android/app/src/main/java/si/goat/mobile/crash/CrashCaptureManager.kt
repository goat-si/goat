package si.goat.mobile.crash

import android.content.Context
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

/**
 * Indirection around `Thread.getDefaultUncaughtExceptionHandler` / `setDefaultUncaughtExceptionHandler`
 * so unit tests can exercise chaining, unwrapping, and failure isolation deterministically.
 */
interface DefaultUncaughtExceptionHandlerAccessor {
    fun get(): Thread.UncaughtExceptionHandler?
    fun set(handler: Thread.UncaughtExceptionHandler?)
}

/**
 * Production [DefaultUncaughtExceptionHandlerAccessor] delegating to [Thread].
 */
object JvmDefaultUncaughtExceptionHandlerAccessor : DefaultUncaughtExceptionHandlerAccessor {
    override fun get(): Thread.UncaughtExceptionHandler? = Thread.getDefaultUncaughtExceptionHandler()

    override fun set(handler: Thread.UncaughtExceptionHandler?) {
        Thread.setDefaultUncaughtExceptionHandler(handler)
    }
}

/**
 * Zero-SDK Android crash capture coordinator.
 *
 * Responsibilities:
 * 1. Failure-isolated installation of a chaining [Thread.UncaughtExceptionHandler] that always
 *    delegates to the previous handler in `finally` and performs zero main-thread disk I/O during
 *    [install].
 * 2. Off-main-thread collection of API 30+ `ActivityManager.getHistoricalProcessExitReasons`
 *    (native crashes, ANRs, foreground/visible LMKs, process crashes).
 * 3. Redaction-first persistence into an [AtomicBoundedCrashStore] (`<= 5` reports, `<= 64 KiB`
 *    each, excluded from Android Auto Backup).
 * 4. Strict opt-in export gate (`optIn = false` by default) with explicit [listPendingReports],
 *    [exportRedactedReport], and [clearAllReports] reverse state.
 */
class CrashCaptureManager(
    private val store: AtomicBoundedCrashStore,
    private val optInStore: CrashOptInStore,
    private val exitReasonProvider: ProcessExitReasonProvider? = null,
    private val exitWatermarkStore: ExitWatermarkStore? = null,
    private val appVersion: String,
    private val appBuild: String,
    private val clock: () -> Long = System::currentTimeMillis,
    private val defaultHandlerAccessor: DefaultUncaughtExceptionHandlerAccessor =
        JvmDefaultUncaughtExceptionHandlerAccessor,
) {
    private val installed = AtomicBoolean(false)
    private val idCounter = AtomicLong(0L)

    @Volatile
    private var activeHandler: GoatUncaughtExceptionHandler? = null

    val isInstalled: Boolean
        get() = installed.get()

    /**
     * Installs the chaining [Thread.UncaughtExceptionHandler] without performing any disk I/O.
     *
     * Idempotent and strictly failure-isolated: any exception during installation is caught and
     * returns `false` so a broken handler can never crash `Application.onCreate`.
     */
    fun install(): Boolean = synchronized(handlerInstallLock) {
        if (installed.get()) return true
        runCatching {
            // Loop-unwrap any prior GoatUncaughtExceptionHandler (e.g., repeated Robolectric app boots)
            // so the handler chain never grows unboundedly while preserving the true prior handler.
            var prior = defaultHandlerAccessor.get()
            while (prior is GoatUncaughtExceptionHandler) {
                prior = prior.previousHandler
            }
            val handler = GoatUncaughtExceptionHandler(
                owner = this,
                previousHandler = prior,
            )
            defaultHandlerAccessor.set(handler)
            activeHandler = handler
            installed.set(true)
            true
        }.getOrDefault(false)
    }

    /**
     * Removes this manager's handler cleanly: restores the previous handler if ours is still the
     * active default handler, or marks ours disabled so downstream handlers are not clobbered.
     */
    fun uninstall() {
        synchronized(handlerInstallLock) {
            val current = activeHandler
            activeHandler = null
            installed.set(false)
            if (current != null) {
                current.disabled.set(true)
                runCatching {
                    if (defaultHandlerAccessor.get() === current) {
                        defaultHandlerAccessor.set(current.previousHandler)
                    }
                }
            }
        }
    }

    /**
     * Collects historical process exits (API 30+) off the main thread. Failure-isolated.
     */
    fun collectHistoricalProcessExits(): Int {
        val provider = exitReasonProvider ?: return 0
        val watermarkStore = exitWatermarkStore ?: return 0
        return runCatching {
            ProcessExitInfoCollector(
                provider = provider,
                store = store,
                watermarkStore = watermarkStore,
                appVersion = appVersion,
                appBuild = appBuild,
                config = store.config,
            ).collectNewExits()
        }.getOrDefault(0)
    }

    /**
     * Returns whether the user has explicitly opted in to crash report export (OFF by default).
     */
    fun isOptedIn(): Boolean = runCatching { optInStore.isOptedIn() }.getOrDefault(false)

    /**
     * Updates the explicit crash export opt-in state.
     */
    fun setOptIn(enabled: Boolean) {
        runCatching { optInStore.setOptIn(enabled) }
    }

    /**
     * Returns metadata-only summaries of all valid pending local crash reports, newest first.
     */
    fun listPendingReports(): List<CrashReportSummary> =
        store.listReports().map(CrashReport::toSummary)

    /**
     * Exports a re-redacted crash report JSON payload strictly behind the opt-in gate.
     *
     * - Returns [CrashExportResult.OptInRequired] whenever [isOptedIn] is `false`.
     * - If [reportId] is null, exports the newest pending report.
     * - Invalid/traversal [reportId] values return [CrashExportResult.NotFound].
     */
    fun exportRedactedReport(reportId: String? = null): CrashExportResult {
        if (!isOptedIn()) return CrashExportResult.OptInRequired
        val raw = if (reportId == null) {
            store.listReports().firstOrNull()
        } else {
            if (!CrashReport.isValidReportId(reportId)) return CrashExportResult.NotFound
            store.readReport(reportId)
        } ?: return CrashExportResult.NotFound

        val redacted = CrashRedactor.redactReport(raw)
        val (bounded, bytes) = CrashReport.enforceByteBudget(redacted, store.config.maxReportBytes)
        return CrashExportResult.Exported(
            report = bounded,
            redactedJson = String(bytes, Charsets.UTF_8),
        )
    }

    /**
     * Full reverse state: deletes all pending crash reports (plus any corrupt or temp files).
     */
    fun clearAllReports(): Int = store.clearAll()

    /**
     * Formats, redacts, and atomically persists [throwable] into the local crash store without
     * invoking the process-terminating default exception handler.
     */
    fun recordThrowableForDiagnostics(thread: Thread, throwable: Throwable): CrashReport? =
        captureUncaughtException(thread, throwable, lockTimeoutMs = null)

    internal fun captureUncaughtException(
        thread: Thread,
        throwable: Throwable,
        lockTimeoutMs: Long? = store.config.crashLockTimeoutMs,
    ): CrashReport? = runCatching {
        val nowMs = runCatching { clock() }.getOrDefault(0L)
        val formatted = CrashRedactor.formatThrowable(
            throwable = throwable,
            maxFrames = store.config.maxStackFrames,
            maxCauseDepth = store.config.maxCauseDepth,
            maxSuppressedPerNode = store.config.maxSuppressedPerNode,
            maxTotalNodes = store.config.maxTotalThrowableNodes,
            maxRawMessageChars = store.config.maxRawMessageChars,
            maxRawStackChars = store.config.maxRawStackChars,
        )
        val threadName = CrashRedactor.redactText(runCatching { thread.name }.getOrDefault("unknown"))
        val seq = idCounter.incrementAndGet()
        val reportId = "uncaught-$nowMs-$seq"
        val report = CrashReport(
            id = reportId,
            timestampMs = nowMs,
            kind = CrashKind.UNCAUGHT_EXCEPTION,
            threadName = threadName,
            exceptionClass = formatted.exceptionClass,
            message = formatted.message,
            stackTrace = formatted.stackTrace,
            appVersion = appVersion,
            appBuild = appBuild,
            processExitReason = null,
            truncated = formatted.truncated,
        )
        store.save(report, lockTimeoutMs = lockTimeoutMs)
    }.getOrNull()

    internal class GoatUncaughtExceptionHandler(
        private val owner: CrashCaptureManager,
        val previousHandler: Thread.UncaughtExceptionHandler?,
    ) : Thread.UncaughtExceptionHandler {
        val disabled = AtomicBoolean(false)

        override fun uncaughtException(thread: Thread, throwable: Throwable) {
            var entered = false
            try {
                if (!disabled.get() && handlingCrash.get() != true) {
                    handlingCrash.set(true)
                    entered = true
                    owner.captureUncaughtException(thread, throwable)
                }
            } catch (_: Throwable) {
                // Never suppress or break propagation on OOM, SOE, or disk I/O failure.
            } finally {
                if (entered) {
                    try {
                        handlingCrash.remove()
                    } catch (_: Throwable) {
                        // Best-effort cleanup; never block delegation to previousHandler.
                    }
                }
                val next = previousHandler
                if (next != null && next !== this) {
                    next.uncaughtException(thread, throwable)
                }
            }
        }
    }

    companion object {
        private val handlerInstallLock = Any()
        private val handlingCrash = ThreadLocal<Boolean>()

        /**
         * Creates a zero-SDK [CrashCaptureManager] wired to app-private `noBackupFilesDir/crash-reports`
         * and lazy [SharedPreferences] opt-in/watermark stores (zero disk I/O on construction).
         */
        fun forContext(
            context: Context,
            appVersion: String,
            appBuild: String,
            config: CrashCaptureConfig = CrashCaptureConfig(),
        ): CrashCaptureManager {
            val appContext = context.applicationContext
            return CrashCaptureManager(
                store = AtomicBoundedCrashStore.forContext(appContext, config),
                optInStore = SharedPreferencesCrashOptInStore(appContext),
                exitReasonProvider = AndroidProcessExitReasonProvider(appContext, config.maxTraceBytes),
                exitWatermarkStore = SharedPreferencesExitWatermarkStore(appContext),
                appVersion = appVersion,
                appBuild = appBuild,
            )
        }
    }
}
