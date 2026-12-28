package si.goat.mobile.features.threads.list

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.launched.GroupSummaryText

/** The name of a project over its threads. A tap closes or opens it. */
@Composable
internal fun ProjectSectionHeader(entry: ThreadListV2Entry.ProjectHeader, onToggle: () -> Unit, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val state = stringResource(if (entry.expanded) R.string.settings_suite_expanded else R.string.settings_suite_collapsed)
    val hint = stringResource(if (entry.expanded) R.string.threads_shelf_close else R.string.threads_shelf_open)
    Row(
        modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(enabled = !entry.disabled, role = Role.Button, onClickLabel = hint, onClick = onToggle)
            .semantics(mergeDescendants = true) { heading(); stateDescription = state }
            .padding(horizontal = 20.dp, vertical = 8.dp).alpha(if (entry.disabled) 0.5f else 1f),
        horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        ThreadsFoldChevron(entry.expanded)
        Column(Modifier.weight(1f)) {
            Text(
                entry.label ?: stringResource(R.string.threads_no_project), color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
            )
            entry.note?.let { Text(it, color = colors.foregroundTertiary, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall) }
            if (entry.parts.isNotEmpty()) GroupSummaryText(entry.parts)
        }
        if (entry.count > 0) Text(countLabel(entry.count, entry.isAtLeast), color = colors.foregroundMuted, style = MaterialTheme.typography.bodySmall)
    }
}
