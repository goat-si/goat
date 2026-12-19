package si.goat.mobile.features.filesbrowser

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.FileEntryKind
import si.goat.mobile.core.FilePreviewResult
import si.goat.mobile.core.FileTreeEntryItem
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
fun FileBreadcrumbBar(
    breadcrumbs: List<FileBreadcrumbItem>,
    onSelect: (FileBreadcrumbItem) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier.horizontalScroll(rememberScrollState()),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        breadcrumbs.forEachIndexed { index, crumb ->
            if (index > 0) {
                Icon(
                    imageVector = Icons.Rounded.ChevronRight,
                    contentDescription = null,
                    tint = colors.foregroundTertiary,
                    modifier = Modifier.size(16.dp),
                )
            }
            val isLast = index == breadcrumbs.lastIndex
            Box(
                modifier = Modifier
                    .widthIn(min = GoatTokens.MinTouchTarget)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clip(RoundedCornerShape(8.dp))
                    .semantics { this.selected = isLast }
                    .clickable(role = Role.Button, onClick = { onSelect(crumb) })
                    .padding(horizontal = 8.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = crumb.title,
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = if (isLast) FontWeight.SemiBold else FontWeight.Normal,
                    color = if (isLast) colors.foreground else colors.foregroundMuted,
                )
            }
        }
    }
}

/**
 * Flat borderless directory/file row inside a single grouped container (PHIL-01 single selection
 * mark, PHIL-03 pure monochrome icons).
 */
@Composable
fun FileTreeRowCard(
    entry: FileTreeEntryItem,
    baseDepth: Int,
    selected: Boolean,
    isFirst: Boolean,
    isLast: Boolean,
    onTap: () -> Unit,
    onNavigateIntoDirectory: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val indentDp = (maxOf(0, entry.depth - baseDepth) * 14).dp
    val rowShape = fileGroupedRowShape(isFirst = isFirst, isLast = isLast, radius = GoatTokens.CardRadius)
    val rowBg = if (selected) colors.groupedCard else colors.card
    val isDir = entry.kind == FileEntryKind.DIRECTORY

    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(rowShape)
            .background(rowBg)
            .drawFileGroupedFrameOverlay(
                borderColor = colors.border,
                drawTop = isFirst,
                drawBottom = isLast,
                radius = GoatTokens.CardRadius,
            ),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .semantics {
                    this.selected = selected
                    if (isDir) {
                        stateDescription = if (entry.expanded) "Expanded folder" else "Collapsed folder"
                    }
                }
                .clickable(onClick = onTap)
                .padding(start = 12.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (indentDp > 0.dp) {
                Spacer(modifier = Modifier.width(indentDp))
            }
            Icon(
                imageVector = if (isDir) Icons.Rounded.Folder else Icons.Rounded.Description,
                contentDescription = null,
                tint = if (isDir) colors.foreground else colors.foregroundMuted,
                modifier = Modifier.size(20.dp),
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = entry.name,
                    style = MaterialTheme.typography.titleMedium,
                    color = if (entry.ignored) colors.foregroundMuted else colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                entry.sizeBytes?.let { bytes ->
                    Text(
                        text = formatByteSize(bytes),
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                    )
                }
            }
            if (isDir) {
                Icon(
                    imageVector = if (entry.expanded) Icons.Rounded.KeyboardArrowDown else Icons.Rounded.KeyboardArrowRight,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
                if (onNavigateIntoDirectory != null) {
                    IconButton(
                        onClick = onNavigateIntoDirectory,
                        modifier = Modifier.size(GoatTokens.MinTouchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.ChevronRight,
                            contentDescription = "Open ${entry.name} folder",
                            tint = colors.foregroundMuted,
                        )
                    }
                }
            }
        }
        if (!isLast) {
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
        }
    }
}

/**
 * Raised preview hero card with two-way pagination (`Previous 200 lines` / `Next 200 lines`)
 * and zero nested bordered sub-cards (PHIL-01, PHIL-04 invariant pagination silhouette).
 */
@Composable
fun FilePreviewPanelCard(
    preview: FilePreviewResult,
    onClose: () -> Unit,
    onLoadPrevious: (() -> Unit)?,
    onLoadMore: (() -> Unit)?,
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
                    .padding(start = 14.dp, end = 4.dp, top = 10.dp, bottom = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = preview.meta.path,
                        style = MaterialTheme.typography.titleMedium,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = "${preview.syntaxHint.uppercase()} · ${formatByteSize(preview.meta.totalBytes)} · ${preview.meta.totalLines} lines",
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                    )
                }
                IconButton(onClick = onClose, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Icon(Icons.Rounded.Close, contentDescription = "Close preview", tint = colors.foregroundMuted)
                }
            }
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

            when {
                preview.isBinaryBlocked -> FailClosedPreviewNotice(
                    title = "Binary file preview blocked",
                    detail = "Binary content (${formatByteSize(preview.meta.totalBytes)}) is withheld fail-closed to keep the viewer safe and responsive.",
                )
                preview.isOversizedBlocked -> FailClosedPreviewNotice(
                    title = "File exceeds mobile preview limit",
                    detail = "This file is ${formatByteSize(preview.meta.totalBytes)}, exceeding the ${formatByteSize(preview.meta.maxPreviewBytes)} safety cap. Inspect it in Terminal or on the host.",
                )
                preview.slice != null -> {
                    val slice = preview.slice
                    val showPagination = slice.startLine > 1 || slice.hasMore
                    if (preview.meta.truncated || showPagination) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .background(colors.groupedCard)
                                .padding(horizontal = 14.dp, vertical = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Text(
                                text = "Lines ${slice.startLine}–${slice.endLine} of ${slice.totalLines}",
                                style = GoatTokens.TabularNumericStyle,
                                color = colors.foregroundMuted,
                            )
                        }
                        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                    }
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(colors.groupedCard)
                            .horizontalScroll(rememberScrollState())
                            .padding(12.dp),
                        verticalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        for (line in slice.lines) {
                            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                                Text(
                                    text = line.lineNumber.toString(),
                                    style = GoatTokens.MonoStyle,
                                    color = colors.foregroundMuted,
                                    textAlign = TextAlign.End,
                                    modifier = Modifier.width(38.dp),
                                )
                                Text(
                                    text = line.text,
                                    style = GoatTokens.MonoStyle,
                                    color = colors.foreground,
                                    softWrap = false,
                                )
                            }
                        }
                    }
                    if (showPagination) {
                        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                        val canPrev = slice.startLine > 1 && onLoadPrevious != null
                        val canNext = slice.hasMore && onLoadMore != null
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 12.dp, vertical = 10.dp),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            OutlinedButton(
                                onClick = { onLoadPrevious?.invoke() },
                                enabled = canPrev,
                                shape = RoundedCornerShape(12.dp),
                                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                modifier = Modifier
                                    .weight(1f)
                                    .heightIn(min = GoatTokens.MinTouchTarget),
                            ) {
                                Text(
                                    text = "Previous ${FilesBrowserViewModel.MAX_PREVIEW_WINDOW_LINES} lines",
                                    color = if (canPrev) colors.foreground else colors.foregroundTertiary,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            OutlinedButton(
                                onClick = { onLoadMore?.invoke() },
                                enabled = canNext,
                                shape = RoundedCornerShape(12.dp),
                                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                modifier = Modifier
                                    .weight(1f)
                                    .heightIn(min = GoatTokens.MinTouchTarget),
                            ) {
                                Text(
                                    text = "Next ${FilesBrowserViewModel.MAX_PREVIEW_WINDOW_LINES} lines",
                                    color = if (canNext) colors.foreground else colors.foregroundTertiary,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun FailClosedPreviewNotice(title: String, detail: String) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(Icons.Rounded.Warning, contentDescription = null, tint = colors.warning, modifier = Modifier.size(18.dp))
            Text(text = title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        }
        Text(text = detail, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
    }
}

private fun fileGroupedRowShape(isFirst: Boolean, isLast: Boolean, radius: Dp): Shape =
    RoundedCornerShape(
        topStart = if (isFirst) radius else 0.dp,
        topEnd = if (isFirst) radius else 0.dp,
        bottomStart = if (isLast) radius else 0.dp,
        bottomEnd = if (isLast) radius else 0.dp,
    )

private fun Modifier.drawFileGroupedFrameOverlay(
    borderColor: Color,
    drawTop: Boolean,
    drawBottom: Boolean,
    radius: Dp,
): Modifier = drawWithContent {
    drawContent()
    val stroke = GoatTokens.BorderWidth.toPx()
    val half = stroke / 2f
    val r = radius.toPx().coerceAtMost(minOf(size.width, size.height) / 2f)
    val left = half
    val right = size.width - half
    val top = half
    val bottom = size.height - half
    val style = Stroke(width = stroke)

    if (drawTop && drawBottom) {
        val path = Path().apply {
            addRoundRect(RoundRect(left, top, right, bottom, r, r))
        }
        drawPath(path, color = borderColor, style = style)
        return@drawWithContent
    }

    val topOffset = if (drawTop) r else 0f
    val bottomOffset = if (drawBottom) r else 0f

    if (drawTop) {
        val topPath = Path().apply {
            moveTo(left, top + r)
            arcTo(Rect(left, top, left + 2f * r, top + 2f * r), 180f, 90f, false)
            lineTo(right - r, top)
            arcTo(Rect(right - 2f * r, top, right, top + 2f * r), 270f, 90f, false)
        }
        drawPath(topPath, color = borderColor, style = style)
    }

    if (drawBottom) {
        val bottomPath = Path().apply {
            moveTo(right, bottom - r)
            arcTo(Rect(right - 2f * r, bottom - 2f * r, right, bottom), 0f, 90f, false)
            lineTo(left + r, bottom)
            arcTo(Rect(left, bottom - 2f * r, left + 2f * r, bottom), 90f, 90f, false)
        }
        drawPath(bottomPath, color = borderColor, style = style)
    }

    drawLine(borderColor, Offset(left, topOffset), Offset(left, size.height - bottomOffset), strokeWidth = stroke)
    drawLine(borderColor, Offset(right, topOffset), Offset(right, size.height - bottomOffset), strokeWidth = stroke)
}
