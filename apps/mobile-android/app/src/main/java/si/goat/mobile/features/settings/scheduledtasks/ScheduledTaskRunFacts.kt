package si.goat.mobile.features.settings.scheduledtasks

import android.text.format.DateUtils
import androidx.annotation.StringRes
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.res.stringResource
import java.text.SimpleDateFormat
import java.util.Locale
import java.util.TimeZone
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme

/** The most recent run of a task (crates/goat2-contracts/src/scheduled_task.rs ScheduledTaskLastRunStatus). */
enum class ScheduledTaskRunStatus(val wire: String, @param:StringRes val text: Int) {
    NEVER("never", R.string.b22_task_run_never),
    RUNNING("running", R.string.b22_task_run_running),
    SUCCEEDED("succeeded", R.string.b22_task_run_succeeded),
    FAILED("failed", R.string.b22_task_run_failed),
    ;

    companion object {
        fun fromWire(raw: String?): ScheduledTaskRunStatus? = entries.firstOrNull { it.wire == raw }
    }
}

/** RFC 3339 UTC to epoch milliseconds. java.time needs API 26 and the app supports 24. */
internal fun taskInstantMs(raw: String?): Long? {
    val value = raw?.trim()?.takeIf { it.isNotEmpty() } ?: return null
    // The host sends UTC with a varying fraction, and whole seconds are enough here.
    val seconds = value.substringBefore('.').removeSuffix("Z")
    if (!value.endsWith("Z")) return null
    return runCatching {
        SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss", Locale.US).apply {
            timeZone = TimeZone.getTimeZone("UTC")
            isLenient = false
        }.parse(seconds)?.time
    }.getOrNull()
}

/** How the last run ended, why it failed, and when the next one starts. */
@Composable
internal fun ScheduledTaskRunFacts(task: ScheduledTaskRecord) {
    val colors = GoatTheme.colors
    val now = remember(task) { System.currentTimeMillis() }
    task.lastRunStatus?.let { status ->
        val ago = taskInstantMs(task.lastRunAt)?.takeIf { status != ScheduledTaskRunStatus.NEVER }
            ?.let { DateUtils.getRelativeTimeSpanString(it, now, DateUtils.MINUTE_IN_MILLIS).toString() }
        Text(
            listOfNotNull(stringResource(status.text), ago).joinToString(" · "),
            style = MaterialTheme.typography.bodySmall,
            color = if (status == ScheduledTaskRunStatus.FAILED) colors.danger else colors.foregroundMuted,
        )
        task.lastRunError?.takeIf { status == ScheduledTaskRunStatus.FAILED }?.let {
            Text(it, style = MaterialTheme.typography.bodySmall, color = colors.danger, maxLines = 3)
        }
    }
    taskInstantMs(task.nextRunAt)?.takeIf { task.enabled }?.let { next ->
        val text = if (next <= now) {
            stringResource(R.string.b22_task_next_due)
        } else {
            stringResource(R.string.b22_task_next_run, DateUtils.getRelativeTimeSpanString(next, now, DateUtils.MINUTE_IN_MILLIS).toString())
        }
        Text(text, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
    }
}
