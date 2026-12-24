package si.goat.mobile.features.richcontent.markdown

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner

/**
 * Collapsible `<details>` fold matching RN `MarkdownDetailsFold`
 * (`AssistantMarkdownBlocks.tsx:268-296`): hairline top/bottom borders, 48dp Android touch target,
 * disclosure chevron rotating 90 degrees when expanded, TalkBack expanded/collapsed state, and
 * indented body when expanded.
 */
@Composable
internal fun MarkdownDetailsFold(
    summary: String,
    initiallyOpen: Boolean,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    var expanded by rememberSaveable { mutableStateOf(initiallyOpen) }
    MarkdownDetailsFoldView(
        summary = summary,
        expanded = expanded,
        onToggle = { expanded = !expanded },
        modifier = modifier,
        content = content,
    )
}

@Composable
internal fun MarkdownDetailsFoldView(
    summary: String,
    expanded: Boolean,
    onToggle: () -> Unit,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    val resolvedSummary = InlineMarkScanner.strip(summary).ifBlank { stringResource(R.string.rich_details_default_summary) }
    val stateLabel = stringResource(
        if (expanded) R.string.rich_details_expanded else R.string.rich_details_collapsed,
    )
    val actionLabel = stringResource(
        if (expanded) R.string.rich_details_collapse else R.string.rich_details_expand,
    )

    Column(modifier = modifier.fillMaxWidth().padding(vertical = 4.dp)) {
        HorizontalDivider(color = colors.border, thickness = GoatTokens.BorderWidth)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(
                    role = Role.Button,
                    onClickLabel = actionLabel,
                    onClick = onToggle,
                )
                .semantics(mergeDescendants = true) {
                    role = Role.Button
                    contentDescription = resolvedSummary
                    stateDescription = stateLabel
                }
                .padding(vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                imageVector = Icons.Rounded.ChevronRight,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier
                    .size(16.dp)
                    .rotate(if (expanded) 90f else 0f),
            )
            Text(
                text = resolvedSummary,
                style = MaterialTheme.typography.bodyMedium.copy(
                    fontWeight = FontWeight.Medium,
                    color = colors.foreground,
                ),
                modifier = Modifier.weight(1f, fill = false),
            )
        }
        if (expanded) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 20.dp, bottom = 12.dp),
            ) {
                content()
            }
        }
        HorizontalDivider(color = colors.border, thickness = GoatTokens.BorderWidth)
    }
}
