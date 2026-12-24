package si.goat.mobile.features.prs.files

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.RadioButtonUnchecked
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.features.prs.review.ReviewChange
import si.goat.mobile.features.prs.review.ReviewFile
import si.goat.mobile.features.prs.review.ReviewLine
import si.goat.mobile.features.prs.review.ReviewWordDiff
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Row composables for [PullRequestFileDiffScreen]: file header, withheld notice, hunk header,
 * word-diff highlighted code line (reusing [ReviewWordDiff] read-only), and inline comment/draft card.
 */
@Composable
internal fun DiffFileHeaderRow(
    file: PullRequestDiffFile,
    collapsed: Boolean,
    viewed: Boolean,
    showViewedControl: Boolean,
    onToggleCollapse: () -> Unit,
    onToggleViewed: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(Modifier.fillMaxWidth().background(colors.groupedCard)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(role = Role.Button, onClick = onToggleCollapse)
                .padding(start = 12.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                imageVector = if (collapsed) Icons.Rounded.ChevronRight else Icons.Rounded.KeyboardArrowDown,
                contentDescription = if (collapsed) tr("Expand file") else tr("Collapse file"),
                tint = colors.foregroundMuted,
                modifier = Modifier.size(18.dp),
            )
            Column(Modifier.weight(1f)) {
                Text(
                    text = file.path,
                    style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                if (file.previousPath != null) {
                    Text(
                        text = tr("Renamed from ${file.previousPath}"),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            PullRequestDiffStats(additions = file.additions, deletions = file.deletions, compact = true)
            if (showViewedControl) {
                Box(
                    Modifier
                        .size(GoatTokens.MinTouchTarget)
                        .clickable(role = Role.Checkbox, onClick = onToggleViewed)
                        .semantics { contentDescription = if (viewed) tr("Mark unviewed") else tr("Mark viewed") },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = if (viewed) Icons.Rounded.CheckCircle else Icons.Rounded.RadioButtonUnchecked,
                        contentDescription = null,
                        tint = if (viewed) colors.statusOnline else colors.foregroundMuted,
                        modifier = Modifier.size(20.dp),
                    )
                }
            }
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
    }
}

@Composable
internal fun DiffFileNoticeRow(
    text: String,
    actionable: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Text(
        text = text,
        style = MaterialTheme.typography.bodySmall,
        color = if (actionable) colors.link else colors.foregroundMuted,
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.warningSurface)
            .clickable(enabled = actionable, role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 12.dp),
    )
}

@Composable
internal fun DiffHunkRow(row: PullRequestDiffRow.Hunk) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val label = if (row.context.isNullOrBlank()) row.header else "${row.header} ${row.context}"
    Text(
        text = tr(label),
        color = colors.diffHunkForeground,
        style = GoatTokens.MonoStyle.copy(fontSize = 12.sp),
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.diffHunkSurface)
            .padding(horizontal = 12.dp, vertical = 6.dp),
    )
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun DiffCodeLineRow(
    reviewFile: ReviewFile?,
    line: ReviewLine,
    selected: Boolean,
    wordWrap: Boolean,
    onTap: () -> Unit,
    onLongPress: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val displayNumber = line.newLineNumber ?: line.oldLineNumber
    val marker = when (line.change) {
        ReviewChange.ADD -> "+"
        ReviewChange.DELETE -> "-"
        ReviewChange.CONTEXT -> " "
    }
    val ink = when (line.change) {
        ReviewChange.ADD -> colors.diffAddForeground
        ReviewChange.DELETE -> colors.diffRemoveForeground
        ReviewChange.CONTEXT -> colors.foreground
    }
    val rowSurface = when (line.change) {
        ReviewChange.ADD -> colors.diffAddSurface
        ReviewChange.DELETE -> colors.diffRemoveSurface
        ReviewChange.CONTEXT -> colors.card
    }
    val wordHighlight = when (line.change) {
        ReviewChange.ADD -> colors.diffAddForeground.copy(alpha = 0.28f)
        ReviewChange.DELETE -> colors.diffRemoveForeground.copy(alpha = 0.28f)
        ReviewChange.CONTEXT -> colors.foreground.copy(alpha = 0.2f)
    }

    val ranges = remember(reviewFile, line) { computeWordDiffRanges(reviewFile, line) }
    val annotated = remember(line.content, ranges, ink, wordHighlight) {
        buildAnnotatedString {
            if (ranges.isEmpty()) {
                append(line.content)
            } else {
                var cursor = 0
                for (range in ranges) {
                    val start = range.first.coerceIn(0, line.content.length)
                    val end = (range.last + 1).coerceIn(start, line.content.length)
                    if (start > cursor) append(line.content.substring(cursor, start))
                    if (end > start) {
                        withStyle(SpanStyle(color = ink, background = wordHighlight, textDecoration = TextDecoration.None)) {
                            append(line.content.substring(start, end))
                        }
                    }
                    cursor = end
                }
                if (cursor < line.content.length) append(line.content.substring(cursor))
            }
        }
    }

    val lineA11y = buildString {
        append(if (displayNumber != null) tr("Line $displayNumber") else tr("Diff line"))
        when (line.change) {
            ReviewChange.ADD -> append(", added")
            ReviewChange.DELETE -> append(", removed")
            ReviewChange.CONTEXT -> Unit
        }
        if (selected) append(", selected")
    }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 26.dp)
            .background(rowSurface)
            .drawBehind {
                if (!selected) return@drawBehind
                drawRect(color = colors.focus, size = Size(4.dp.toPx(), size.height))
            }
            .combinedClickable(
                role = Role.Button,
                onClick = onTap,
                onLongClick = onLongPress,
            )
            .semantics { contentDescription = lineA11y }
            .padding(vertical = 3.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Text(
            text = displayNumber?.toString().orEmpty(),
            color = colors.foregroundMuted,
            style = GoatTokens.MonoStyle.copy(fontSize = 12.sp),
            modifier = Modifier.width(44.dp).padding(start = 8.dp),
        )
        Text(
            text = marker,
            color = ink,
            style = GoatTokens.MonoStyle.copy(fontSize = 12.sp),
            modifier = Modifier.width(14.dp),
        )
        val textModifier = if (wordWrap) {
            Modifier.weight(1f).padding(end = 12.dp)
        } else {
            Modifier.weight(1f).horizontalScroll(rememberScrollState()).padding(end = 12.dp)
        }
        Text(
            text = annotated,
            color = ink,
            style = GoatTokens.MonoStyle.copy(fontSize = 12.sp),
            softWrap = wordWrap,
            modifier = textModifier,
        )
    }
}

@Composable
internal fun DiffCommentCardRow(
    row: PullRequestDiffRow.Comment,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 6.dp)
            .clickable(role = Role.Button, onClick = onClick),
    ) {
        Column(
            Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            val parts = row.commentText.split('\n')
            parts.forEachIndexed { index, part ->
                Text(
                    text = part,
                    style = if (index == 0) MaterialTheme.typography.labelMedium else MaterialTheme.typography.bodySmall,
                    color = if (index == 0) colors.foreground else colors.foregroundMuted,
                )
            }
        }
    }
}

private fun computeWordDiffRanges(reviewFile: ReviewFile?, line: ReviewLine): List<IntRange> {
    if (reviewFile == null) return emptyList()
    val pairIndex = line.comparisonIndex ?: return emptyList()
    val counterpart = reviewFile.lines.getOrNull(pairIndex) ?: return emptyList()
    return when (line.change) {
        ReviewChange.DELETE -> ReviewWordDiff.ranges(line.content, counterpart.content).first
        ReviewChange.ADD -> ReviewWordDiff.ranges(counterpart.content, line.content).second
        ReviewChange.CONTEXT -> emptyList()
    }
}

internal fun copyDiffLine(context: Context, text: String) {
    val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
    manager.setPrimaryClip(ClipData.newPlainText("Diff line", text))
}
