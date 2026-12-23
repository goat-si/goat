package ai.trygoat.bridge.diag

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Context
import android.os.Build

enum class ExitCause { STOPPED_BY_SYSTEM, STOPPED_BY_PERSON, CRASHED }

class ExitRecord(val reason: Int, val status: Int, val atMs: Long)

/** Finds out whether Android or the phone maker stopped the app, so the person learns why the link was gone. */
object ExitDiagnosis {
    private const val SIGKILL = 9
    private const val DAY_MS = 24 * 60 * 60 * 1000L

    fun latest(context: Context, seenUntilMs: Long, nowMs: Long): Pair<ExitCause, Long>? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return null
        val manager = context.getSystemService(ActivityManager::class.java)
        val records = manager.getHistoricalProcessExitReasons(context.packageName, 0, 10)
            .map { ExitRecord(it.reason, it.status, it.timestamp) }
        return classify(records, seenUntilMs, nowMs)
    }

    fun classify(records: List<ExitRecord>, seenUntilMs: Long, nowMs: Long): Pair<ExitCause, Long>? = records
        .filter { it.atMs > seenUntilMs && nowMs - it.atMs < DAY_MS }
        .sortedByDescending { it.atMs }
        .firstNotNullOfOrNull { record -> cause(record)?.let { it to record.atMs } }

    private fun cause(record: ExitRecord): ExitCause? = when (record.reason) {
        ApplicationExitInfo.REASON_LOW_MEMORY,
        ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE,
        ApplicationExitInfo.REASON_FREEZER,
        ApplicationExitInfo.REASON_OTHER,
        -> ExitCause.STOPPED_BY_SYSTEM
        ApplicationExitInfo.REASON_SIGNALED -> ExitCause.STOPPED_BY_SYSTEM.takeIf { record.status == SIGKILL }
        ApplicationExitInfo.REASON_USER_REQUESTED -> ExitCause.STOPPED_BY_PERSON
        ApplicationExitInfo.REASON_CRASH,
        ApplicationExitInfo.REASON_CRASH_NATIVE,
        ApplicationExitInfo.REASON_ANR,
        -> ExitCause.CRASHED
        else -> null
    }
}

