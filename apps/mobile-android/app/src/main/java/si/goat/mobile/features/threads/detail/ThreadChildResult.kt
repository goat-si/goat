package si.goat.mobile.features.threads.detail

import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

/** The first line of a worker's result: `[child thread <id> "<title>" finished: <status>]` (RN `childSubagents.ts:20-38`). */
internal data class ThreadChildResult(val threadId: String, val title: String, val status: String, val body: String) {
    companion object {
        private val HEADER = Regex("""^\s*\[child thread ([^\s\]"]+)(?:\s+"([^"\n]*)")?\s+finished:\s*([^\]\n]+)]\s*""", RegexOption.IGNORE_CASE)

        fun parse(text: String): ThreadChildResult? = HEADER.find(text)?.let { match ->
            val (id, title, status) = match.destructured
            ThreadChildResult(id.trim(), title.trim(), status.trim().lowercase(), text.substring(match.range.last + 1).trim())
        }
    }
}

/** Says which worker finished and how, in place of the raw header. */
@Composable
internal fun childResultPresentation(result: ThreadChildResult, base: ThreadInternalDeliveryPresentation): ThreadInternalDeliveryPresentation {
    val name = result.title.ifEmpty { base.senderLabel ?: ThreadRemoteReportsParser.shortThreadIdLabel(result.threadId) }
    val summary = stringResource(when (result.status) {
        "completed", "done", "succeeded" -> R.string.b22t_child_finished
        "failed", "error" -> R.string.b22t_child_failed
        else -> R.string.b22t_child_stopped
    }, name)
    return base.copy(senderLabel = name, senderThreadId = result.threadId, summary = summary, body = result.body.ifEmpty { summary })
}
