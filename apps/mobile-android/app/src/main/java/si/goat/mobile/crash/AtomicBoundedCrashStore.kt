package si.goat.mobile.crash

import android.content.Context
import android.os.Build
import android.system.Os
import android.system.OsConstants
import androidx.annotation.RequiresApi
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.locks.ReentrantLock

/**
 * Atomic, bounded, corruption-resilient local crash report ring store.
 *
 * - Stores at most [CrashCaptureConfig.maxReports] (default 5) JSON files, each strictly
 *   `<= CrashCaptureConfig.maxReportBytes` (default 64 KiB UTF-8).
 * - Resolves storage lazily via [storeDirProvider] so construction during `Application.onCreate`
 *   performs zero main-thread disk I/O.
 * - Uses unique temp-file write + best-effort `fd.sync()` + atomic rename (API 26+ `Files.move`
 *   guarded behind `@RequiresApi(O)`, POSIX `Os.rename` on API 24–25, with `File.renameTo`
 *   fallback) so partial writes never corrupt existing reports.
 * - Enforces strict report-ID allowlisting and canonical-path containment against traversal and
 *   symlinks inside the crash store directory.
 */
class AtomicBoundedCrashStore(
    private val storeDirProvider: () -> File,
    val config: CrashCaptureConfig = CrashCaptureConfig(),
    private val fallbackDirProvider: (() -> File)? = null,
) {
    private val lock = ReentrantLock()
    private val writeSeq = AtomicLong(0L)

    /**
     * Atomically persists [report] (enforcing the 64 KiB UTF-8 budget and 5-report ring eviction).
     *
     * When [lockTimeoutMs] is provided (e.g., on the fatal uncaught exception path), returns `null`
     * cleanly if the lock cannot be acquired within the timeout rather than deadlocking the crash.
     */
    fun save(report: CrashReport, lockTimeoutMs: Long? = null): CrashReport? {
        if (!CrashReport.isValidReportId(report.id)) return null
        val acquired = acquireLock(lockTimeoutMs)
        if (!acquired) return null
        try {
            val dir = resolveVerifiedDirectory(createIfMissing = true) ?: return null
            val canonicalDir = runCatching { dir.canonicalFile }.getOrNull() ?: return null
            val (boundedReport, bytes) = CrashReport.enforceByteBudget(report, config.maxReportBytes)
            if (bytes.size > config.maxReportBytes) return null

            val targetName = fileNameForId(boundedReport.id)
            val targetFile = File(canonicalDir, targetName)
            if (!isSafelyContained(canonicalDir, targetFile)) return null

            val tmpName = "$FILE_PREFIX${boundedReport.id}-${System.nanoTime()}-${writeSeq.incrementAndGet()}$TEMP_SUFFIX"
            val tmpFile = File(canonicalDir, tmpName)
            if (!isSafelyContained(canonicalDir, tmpFile)) return null

            var moved = false
            try {
                FileOutputStream(tmpFile).use { fos ->
                    fos.write(bytes)
                    fos.flush()
                    runCatching { fos.fd.sync() }
                }
                moved = atomicReplace(tmpFile, targetFile)
            } catch (_: Throwable) {
                moved = false
            } finally {
                if (!moved) {
                    runCatching { if (tmpFile.exists()) tmpFile.delete() }
                }
            }
            if (!moved) return null

            cleanupAndEvictLocked(canonicalDir)
            return boundedReport
        } catch (_: Throwable) {
            return null
        } finally {
            lock.unlock()
        }
    }

    /**
     * Reads all valid stored crash reports ordered newest-first by `(timestampMs, id)`.
     * Corrupt, malformed, or oversized files are safely skipped without throwing.
     */
    fun listReports(): List<CrashReport> {
        lock.lock()
        try {
            val dir = resolveVerifiedDirectory(createIfMissing = false) ?: return emptyList()
            val canonicalDir = runCatching { dir.canonicalFile }.getOrNull() ?: return emptyList()
            return scanReportsLocked(canonicalDir).valid
                .sortedWith(REPORT_NEWEST_FIRST)
                .map { it.report }
        } catch (_: Throwable) {
            return emptyList()
        } finally {
            lock.unlock()
        }
    }

    /**
     * Reads a single report by strictly validated [reportId], or `null` if missing/corrupt/invalid.
     */
    fun readReport(reportId: String): CrashReport? {
        if (!CrashReport.isValidReportId(reportId)) return null
        lock.lock()
        try {
            val dir = resolveVerifiedDirectory(createIfMissing = false) ?: return null
            val canonicalDir = runCatching { dir.canonicalFile }.getOrNull() ?: return null
            val target = File(canonicalDir, fileNameForId(reportId))
            if (!target.isFile || !isSafelyContained(canonicalDir, target)) return null
            val parsed = readBoundedReportFile(target) ?: return null
            return if (parsed.id == reportId) parsed else null
        } catch (_: Throwable) {
            return null
        } finally {
            lock.unlock()
        }
    }

    /**
     * Full reverse state: deletes every report, corrupt file, and temp file in the store directory.
     */
    fun clearAll(): Int {
        lock.lock()
        try {
            val dir = resolveVerifiedDirectory(createIfMissing = false) ?: return 0
            val canonicalDir = runCatching { dir.canonicalFile }.getOrNull() ?: return 0
            val files = canonicalDir.listFiles().orEmpty()
            var deleted = 0
            for (file in files) {
                if (!isSafelyContained(canonicalDir, file)) continue
                if (file.isFile && runCatching { file.delete() }.getOrDefault(false)) {
                    deleted++
                }
            }
            return deleted
        } catch (_: Throwable) {
            return 0
        } finally {
            lock.unlock()
        }
    }

    private fun acquireLock(timeoutMs: Long?): Boolean = if (timeoutMs == null) {
        lock.lock()
        true
    } else {
        runCatching { lock.tryLock(timeoutMs, TimeUnit.MILLISECONDS) }.getOrDefault(false)
    }

    private fun resolveVerifiedDirectory(createIfMissing: Boolean): File? {
        val primary = runCatching { storeDirProvider() }.getOrNull()
        val verifiedPrimary = primary?.let { verifyDirectory(it, createIfMissing) }
        if (verifiedPrimary != null) return verifiedPrimary
        val fallback = fallbackDirProvider?.let { runCatching { it() }.getOrNull() } ?: return null
        return verifyDirectory(fallback, createIfMissing)
    }

    private fun verifyDirectory(dir: File, createIfMissing: Boolean): File? {
        if (isSymbolicLinkCompat(dir)) return null
        if (!dir.exists()) {
            if (!createIfMissing) return null
            if (!runCatching { dir.mkdirs() }.getOrDefault(false) && !dir.isDirectory) return null
        }
        if (!dir.isDirectory || isSymbolicLinkCompat(dir)) return null
        return dir
    }

    private fun isSafelyContained(canonicalDir: File, candidate: File): Boolean {
        if (isSymbolicLinkCompat(candidate)) return false
        val canonicalCandidate = runCatching { candidate.canonicalFile }.getOrNull() ?: return false
        return canonicalCandidate.parentFile == canonicalDir && canonicalCandidate.name == candidate.name
    }

    private fun cleanupAndEvictLocked(canonicalDir: File) {
        val scan = scanReportsLocked(canonicalDir)
        for (stale in scan.staleTempFiles) {
            runCatching { stale.delete() }
        }
        for (corrupt in scan.corruptJsonFiles) {
            runCatching { corrupt.delete() }
        }
        val sortedValid = scan.valid.sortedWith(REPORT_NEWEST_FIRST)
        if (sortedValid.size > config.maxReports) {
            for (entry in sortedValid.drop(config.maxReports)) {
                runCatching { entry.file.delete() }
            }
        }
    }

    private fun scanReportsLocked(canonicalDir: File): DirectoryScanResult {
        val allEntries = canonicalDir.listFiles().orEmpty()
            .take(config.maxDirScanEntries)
        val valid = mutableListOf<StoredReportEntry>()
        val corruptJson = mutableListOf<File>()
        val staleTmp = mutableListOf<File>()

        for (file in allEntries) {
            if (!file.isFile || !isSafelyContained(canonicalDir, file)) continue
            val name = file.name
            when {
                name.endsWith(TEMP_SUFFIX) -> staleTmp.add(file)
                name.endsWith(JSON_SUFFIX) -> {
                    val report = readBoundedReportFile(file)
                    if (report != null) {
                        valid.add(StoredReportEntry(file, report))
                    } else {
                        corruptJson.add(file)
                    }
                }
            }
        }
        return DirectoryScanResult(valid = valid, corruptJsonFiles = corruptJson, staleTempFiles = staleTmp)
    }

    private fun readBoundedReportFile(file: File): CrashReport? {
        val limit = config.maxReportBytes
        val length = runCatching { file.length() }.getOrDefault(-1L)
        if (length <= 0L || length > limit.toLong()) return null
        val bytes = readBoundedBytes(file, limit) ?: return null
        val text = runCatching { String(bytes, Charsets.UTF_8) }.getOrNull() ?: return null
        return CrashReport.fromJsonString(text)
    }

    private fun readBoundedBytes(file: File, maxBytes: Int): ByteArray? = runCatching {
        FileInputStream(file).use { input ->
            val out = ByteArrayOutputStream(minOf(maxBytes, 4096))
            val buf = ByteArray(4096)
            var total = 0
            while (true) {
                val read = input.read(buf)
                if (read <= 0) break
                total += read
                if (total > maxBytes) return null
                out.write(buf, 0, read)
            }
            out.toByteArray()
        }
    }.getOrNull()

    private fun atomicReplace(tmpFile: File, targetFile: File): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            if (Api26FileOps.atomicMove(tmpFile, targetFile)) return true
        }
        // POSIX rename(2) via android.system.Os (API 21+) atomically replaces targetFile within same dir.
        val osRenamed = runCatching {
            Os.rename(tmpFile.path, targetFile.path)
            true
        }.getOrDefault(false)
        if (osRenamed) return true
        return runCatching { tmpFile.renameTo(targetFile) }.getOrDefault(false)
    }

    private fun isSymbolicLinkCompat(file: File): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            return Api26FileOps.isSymbolicLink(file)
        }
        // API 21+ POSIX lstat fallback for API 24-25 parity.
        return runCatching {
            OsConstants.S_ISLNK(Os.lstat(file.path).st_mode)
        }.getOrDefault(false)
    }

    private fun fileNameForId(id: String): String = "$FILE_PREFIX$id$JSON_SUFFIX"

    private data class StoredReportEntry(val file: File, val report: CrashReport)

    private data class DirectoryScanResult(
        val valid: List<StoredReportEntry>,
        val corruptJsonFiles: List<File>,
        val staleTempFiles: List<File>,
    )

    @RequiresApi(Build.VERSION_CODES.O)
    private object Api26FileOps {
        fun atomicMove(source: File, target: File): Boolean = runCatching {
            Files.move(
                source.toPath(),
                target.toPath(),
                StandardCopyOption.ATOMIC_MOVE,
                StandardCopyOption.REPLACE_EXISTING,
            )
            true
        }.getOrElse {
            runCatching {
                Files.move(
                    source.toPath(),
                    target.toPath(),
                    StandardCopyOption.REPLACE_EXISTING,
                )
                true
            }.getOrDefault(false)
        }

        fun isSymbolicLink(file: File): Boolean = runCatching {
            Files.isSymbolicLink(file.toPath())
        }.getOrDefault(false)
    }

    companion object {
        const val CRASH_REPORTS_DIR_NAME: String = "crash-reports"
        private const val FILE_PREFIX = "crash-"
        private const val JSON_SUFFIX = ".json"
        private const val TEMP_SUFFIX = ".tmp"

        private val REPORT_NEWEST_FIRST: Comparator<StoredReportEntry> =
            compareByDescending<StoredReportEntry> { it.report.timestampMs }
                .thenByDescending { it.report.id }

        /**
         * Lazily resolves `noBackupFilesDir/crash-reports` (excluded from Android Auto Backup),
         * falling back to `cacheDir/crash-reports` if `noBackupFilesDir` is unavailable.
         */
        fun forContext(
            context: Context,
            config: CrashCaptureConfig = CrashCaptureConfig(),
        ): AtomicBoundedCrashStore {
            val appContext = context.applicationContext
            return AtomicBoundedCrashStore(
                storeDirProvider = {
                    val base = runCatching { appContext.noBackupFilesDir }.getOrNull()
                        ?: appContext.cacheDir
                    File(base, CRASH_REPORTS_DIR_NAME)
                },
                config = config,
                fallbackDirProvider = {
                    File(appContext.cacheDir, CRASH_REPORTS_DIR_NAME)
                },
            )
        }
    }
}
