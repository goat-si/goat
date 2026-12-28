package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.CodeCellApproval

/** Which call is blocked, with what, and what the script did before it (web `CodeCellApprovalContext.tsx`). */
@Composable
internal fun ThreadCodeCellApprovalDetails(cell: CodeCellApproval) {
    val colors = GoatTheme.colors
    val code = PendingBodyStyle.copy(fontFamily = FontFamily.Monospace)
    Column(Modifier.fillMaxWidth().testTag("thread-code-cell-approval"), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        val label = cell.blockedLine?.let { stringResource(R.string.b25_cell_blocked_at, it) } ?: stringResource(R.string.b25_cell_blocked)
        Text(label, style = PendingNoteStyle, color = colors.foregroundMuted)
        GoatSelectionContainer { Text(cell.blockedPath, style = code.copy(fontWeight = FontWeight.Medium), color = colors.foreground) }
        cell.argsSummary?.let { arguments ->
            Text(stringResource(R.string.b25_cell_arguments), style = PendingNoteStyle, color = colors.foregroundMuted)
            GoatSelectionContainer {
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

/** Stands beside the answers and outside of any part that scrolls. The arguments themselves can be scrolled out of sight. */
@Composable
internal fun CutArgumentsNote() = Text(stringResource(R.string.b34_cell_arguments_cut), style = PendingBodyStyle, color = GoatTheme.colors.warning)
