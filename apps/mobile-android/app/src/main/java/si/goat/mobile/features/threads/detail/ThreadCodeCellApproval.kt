package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme

internal data class CodeCellStep(val index: Int, val path: String, val status: String)

/** The call of a script that waits for a person (`request.opened` `codeCellApproval`, run_events.rs). */
internal data class CodeCellApproval(
    val blockedPath: String, val blockedStep: Int?, val blockedLine: Int?, val argsSummary: String?, val completedSteps: List<CodeCellStep>,
)

/** Kept by request id beside the approval, whose own model has no place for a script. */
internal object CodeCellApprovals {
    private const val LIMIT = 200
    private val byRequest = object : LinkedHashMap<String, CodeCellApproval>() {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, CodeCellApproval>?) = size > LIMIT
    }

    fun of(requestId: String): CodeCellApproval? = synchronized(byRequest) { byRequest[requestId] }

    /** [request] may carry the metadata itself or in its item. */
    fun record(requestId: String, request: JSONObject) {
        if (requestId.isBlank()) return
        val meta = request.optJSONObject("codeCellApproval") ?: request.optJSONObject("item")?.optJSONObject("codeCellApproval") ?: return
        val parsed = parse(meta) ?: return
        synchronized(byRequest) { byRequest[requestId] = parsed }
    }

    fun parse(meta: JSONObject): CodeCellApproval? {
        val steps = meta.optJSONArray("completedSteps")
        return CodeCellApproval(
            blockedPath = meta.text("blockedPath") ?: return null,
            blockedStep = meta.number("blockedStep"), blockedLine = meta.number("blockedLine"), argsSummary = meta.text("blockedArgsSummary"),
            completedSteps = (0 until (steps?.length() ?: 0)).mapNotNull { at ->
                val step = steps?.optJSONObject(at) ?: return@mapNotNull null
                CodeCellStep(step.number("stepIndex") ?: at, step.text("path") ?: return@mapNotNull null, step.text("status").orEmpty())
            },
        )
    }

    private fun JSONObject.text(key: String): String? = if (isNull(key)) null else optString(key, "").trim().ifEmpty { null }
    private fun JSONObject.number(key: String): Int? = if (isNull(key) || !has(key)) null else optInt(key)
}

/** Which call is blocked, with what, and what the script did before it (web `CodeCellApprovalContext.tsx`). */
@Composable
internal fun ThreadCodeCellApprovalDetails(cell: CodeCellApproval) {
    val colors = GoatTheme.colors
    val code = PendingBodyStyle.copy(fontFamily = FontFamily.Monospace)
    Column(Modifier.fillMaxWidth().testTag("thread-code-cell-approval"), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        val label = cell.blockedLine?.let { stringResource(R.string.b25_cell_blocked_at, it) } ?: stringResource(R.string.b25_cell_blocked)
        Text(label, style = PendingNoteStyle, color = colors.foregroundMuted)
        SelectionContainer { Text(cell.blockedPath, style = code.copy(fontWeight = FontWeight.Medium), color = colors.foreground) }
        cell.argsSummary?.let { arguments ->
            Text(stringResource(R.string.b25_cell_arguments), style = PendingNoteStyle, color = colors.foregroundMuted)
            SelectionContainer {
                Text(
                    arguments, style = PendingNoteStyle.copy(fontFamily = FontFamily.Monospace), color = colors.foreground,
                    modifier = Modifier.fillMaxWidth().background(colors.groupedCard, RoundedCornerShape(8.dp)).padding(horizontal = 8.dp, vertical = 6.dp),
                )
            }
        }
        if (cell.completedSteps.isNotEmpty()) {
            Text(stringResource(R.string.b25_cell_done), style = PendingNoteStyle, color = colors.foregroundMuted)
            for (step in cell.completedSteps) {
                Text(
                    listOf(step.path, step.status).filter { it.isNotEmpty() }.joinToString(" · "),
                    style = PendingNoteStyle.copy(fontFamily = FontFamily.Monospace), color = colors.foregroundMuted,
                )
            }
        }
    }
}
