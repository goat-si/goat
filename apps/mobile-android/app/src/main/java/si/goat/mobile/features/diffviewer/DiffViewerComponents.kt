package si.goat.mobile.features.diffviewer

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.RadioButtonUnchecked
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.DiffFileStatus
import si.goat.mobile.core.DiffFileSummaryItem
import si.goat.mobile.core.DiffHunkItem
import si.goat.mobile.core.DiffLineItem
import si.goat.mobile.core.DiffLineKind
import si.goat.mobile.core.PrReviewCommentItem
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
fun DiffFileRowCard(
    file: DiffFileSummaryItem,
    selected: Boolean,
    onSelect: () -> Unit,
    onToggleReviewed: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val statusFg = when (file.status) {
        DiffFileStatus.ADDED -> colors.diffAddForeground
        DiffFileStatus.DELETED -> colors.diffRemoveForeground
        DiffFileStatus.MODIFIED -> colors.focus
        DiffFileStatus.RENAMED -> colors.warning
        DiffFileStatus.BINARY -> colors.foregroundMuted
    }
    val statusBg = when (file.status) {
        DiffFileStatus.ADDED -> colors.diffAddSurface
        DiffFileStatus.DELETED -> colors.diffRemoveSurface
        DiffFileStatus.MODIFIED -> colors.diffHunkSurface
        DiffFileStatus.RENAMED -> colors.groupedCard
        DiffFileStatus.BINARY -> colors.groupedCard
    }

    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = if (selected) colors.groupedCard else colors.card,
        border = BorderStroke(
            width = if (selected) 1.5.dp else GoatTokens.BorderWidth,
            color = if (selected) colors.primary else colors.border,
        ),
        modifier = modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(onClick = onSelect)
                .padding(start = 12.dp, end = 4.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(24.dp)
                    .background(statusBg, RoundedCornerShape(6.dp)),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = file.status.shortCode,
                    style = MaterialTheme.typography.labelSmall,
                    color = statusFg,
                )
            }

            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = file.path.substringAfterLast('/'),
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = file.path,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            if (file.isBinary) {
                Surface(
                    shape = RoundedCornerShape(8.dp),
                    color = colors.groupedCard,
                ) {
                    Text(
                        text = "BIN",
                        style = MaterialTheme.typography.labelSmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                    )
                }
            } else {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(
                        text = "+${file.additions}",
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.diffAddForeground,
                    )
                    Text(
                        text = "-${file.deletions}",
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.diffRemoveForeground,
                    )
                }
            }

            IconButton(
                onClick = onToggleReviewed,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = if (file.reviewed) Icons.Rounded.CheckCircle else Icons.Rounded.RadioButtonUnchecked,
                    contentDescription = if (file.reviewed) "Mark unreviewed" else "Mark reviewed",
                    tint = if (file.reviewed) colors.statusOnline else colors.foregroundMuted,
                    modifier = Modifier.size(20.dp),
                )
            }
        }
    }
}

@Composable
fun DiffHunkCard(
    hunk: DiffHunkItem,
    collapsed: Boolean,
    comments: List<PrReviewCommentItem>,
    onToggleCollapse: () -> Unit,
    onCopyHunk: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(colors.diffHunkSurface)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(onClick = onToggleCollapse)
                    .padding(start = 10.dp, end = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(
                    imageVector = if (collapsed) Icons.Rounded.KeyboardArrowRight else Icons.Rounded.KeyboardArrowDown,
                    contentDescription = null,
                    tint = colors.diffHunkForeground,
                    modifier = Modifier.size(18.dp),
                )
                Text(
                    text = hunk.header,
                    style = GoatTokens.MonoStyle,
                    color = colors.diffHunkForeground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                IconButton(
                    onClick = onCopyHunk,
                    modifier = Modifier.size(GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.ContentCopy,
                        contentDescription = "Copy hunk",
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }

            if (!collapsed) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                ) {
                    for (line in hunk.lines) {
                        DiffCodeLineRow(line = line)
                    }
                }

                if (comments.isNotEmpty()) {
                    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(colors.groupedCard)
                            .padding(10.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        for (comment in comments) {
                            DiffReviewCommentCard(comment = comment)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun DiffCodeLineRow(line: DiffLineItem) {
    val colors = GoatTheme.colors
    val prefix = when (line.kind) {
        DiffLineKind.ADDITION -> "+"
        DiffLineKind.DELETION -> "-"
        DiffLineKind.CONTEXT -> " "
        DiffLineKind.NO_NEWLINE -> "\\"
    }
    val bg = when (line.kind) {
        DiffLineKind.ADDITION -> colors.diffAddSurface
        DiffLineKind.DELETION -> colors.diffRemoveSurface
        DiffLineKind.CONTEXT -> colors.card
        DiffLineKind.NO_NEWLINE -> colors.groupedCard
    }
    val fg = when (line.kind) {
        DiffLineKind.ADDITION -> colors.diffAddForeground
        DiffLineKind.DELETION -> colors.diffRemoveForeground
        DiffLineKind.CONTEXT -> colors.foreground
        DiffLineKind.NO_NEWLINE -> colors.foregroundMuted
    }

    Row(
        modifier = Modifier
            .background(bg)
            .padding(horizontal = 8.dp, vertical = 2.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            text = line.oldLine?.toString().orEmpty(),
            style = GoatTokens.MonoStyle,
            color = colors.foregroundMuted,
            textAlign = TextAlign.End,
            modifier = Modifier.width(34.dp),
        )
        Text(
            text = line.newLine?.toString().orEmpty(),
            style = GoatTokens.MonoStyle,
            color = colors.foregroundMuted,
            textAlign = TextAlign.End,
            modifier = Modifier.width(34.dp),
        )
        Text(
            text = "$prefix${line.content}",
            style = GoatTokens.MonoStyle,
            color = fg,
            softWrap = false,
        )
    }
}

@Composable
fun DiffReviewCommentCard(
    comment: PrReviewCommentItem,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(10.dp),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(10.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(
                        text = comment.author,
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foreground,
                    )
                    if (comment.line != null) {
                        Text(
                            text = "L${comment.line}",
                            style = GoatTokens.TabularNumericStyle,
                            color = colors.foregroundMuted,
                        )
                    }
                }
                Text(
                    text = if (comment.resolved) "Resolved" else "Open",
                    style = MaterialTheme.typography.labelSmall,
                    color = if (comment.resolved) colors.statusOnline else colors.attention,
                )
            }
            Text(
                text = comment.body,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foreground,
            )
        }
    }
}
