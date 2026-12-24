package si.goat.mobile.features.threads.detail

import androidx.annotation.PluralsRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.pluralStringResource
import si.goat.mobile.R
import si.goat.mobile.designsystem.l10n.CopyTranslator
import si.goat.mobile.designsystem.l10n.threadCopy
import si.goat.mobile.features.threads.ThreadFeedToolAction

/** One counted part of a work summary, such as "Changed 2 files". Without an [action] it counts what the summary leaves out. */
data class ThreadWorkPart(val action: ThreadFeedToolAction?, val count: Int)

/** [summary] in the phone's language. English keeps its sentence, other languages list the [parts]. */
@Composable
internal fun threadWorkSummary(summary: String, parts: List<ThreadWorkPart>): String {
    val copy = threadCopy()
    if (copy.isSource || parts.isEmpty()) return copy(summary)
    return parts.map { pluralStringResource(workPhrase(it.action), it.count, it.count) }.joinToString(", ").replaceFirstChar { it.uppercase() }
}

/** The line under a thread in a menu: "Thread" with its machine is the app's, anything else is a name. */
internal fun CopyTranslator.threadLine(text: String): String = if (text == "Thread" || text.startsWith("Thread · ")) this(text) else text

@PluralsRes
private fun workPhrase(action: ThreadFeedToolAction?): Int = when (action) {
    ThreadFeedToolAction.READ -> R.plurals.b31_work_read
    ThreadFeedToolAction.LIST -> R.plurals.b31_work_list
    ThreadFeedToolAction.EDIT -> R.plurals.b31_work_edit
    ThreadFeedToolAction.COMMAND -> R.plurals.b31_work_command
    ThreadFeedToolAction.THREAD_CREATE -> R.plurals.b31_work_thread
    ThreadFeedToolAction.DEVICE -> R.plurals.b31_work_device
    ThreadFeedToolAction.BROWSER -> R.plurals.b31_work_browser
    ThreadFeedToolAction.SEARCH -> R.plurals.b31_work_web
    ThreadFeedToolAction.CODE_SEARCH -> R.plurals.b31_work_code
    ThreadFeedToolAction.OTHER -> R.plurals.b31_work_tool
    ThreadFeedToolAction.UPDATE -> R.plurals.b31_work_update
    null -> R.plurals.b31_work_other
}
