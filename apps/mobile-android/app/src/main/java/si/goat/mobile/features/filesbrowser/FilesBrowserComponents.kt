package si.goat.mobile.features.filesbrowser

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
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
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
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
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        breadcrumbs.forEachIndexed { index, crumb ->
            if (index > 0) {
                Icon(
                    imageVector = Icons.Rounded.ChevronRight,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
            }
            val isLast = index == breadcrumbs.lastIndex
            Surface(
                onClick = { onSelect(crumb) },
                shape = RoundedCornerShape(10.dp),
                color = if (isLast) colors.groupedCard else colors.screen,
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = crumb.title,
                        style = MaterialTheme.typography.labelLarge,
                        color = if (isLast) colors.primary else colors.foregroundMuted,
                    )
                }
            }
        }
    }
}

@Composable
fun FileTreeRowCard(
    entry: FileTreeEntryItem,
    baseDepth: Int,
    selected: Boolean,
    onTap: () -> Unit,
    onNavigateIntoDirectory: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val indentDp = (maxOf(0, entry.depth - baseDepth) * 14).dp
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = if (selected) colors.groupedCard else colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, if (selected) colors.primary else colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(onClick = onTap)
                .padding(start = 12.dp, end = 4.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (indentDp > 0.dp) {
                Spacer(modifier = Modifier.width(indentDp))
            }
            Icon(
                imageVector = if (entry.kind == FileEntryKind.DIRECTORY) Icons.Rounded.Folder else Icons.Rounded.Description,
                contentDescription = null,
                tint = if (entry.kind == FileEntryKind.DIRECTORY) colors.focus else colors.foreground,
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
            if (entry.kind == FileEntryKind.DIRECTORY) {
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
    }
}

@Composable
fun FilePreviewPanelCard(
    preview: FilePreviewResult,
    onClose: () -> Unit,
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
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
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
                    if (preview.meta.truncated) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .background(colors.groupedCard, RoundedCornerShape(10.dp))
                                .padding(10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Icon(Icons.Rounded.Warning, contentDescription = null, tint = colors.warning, modifier = Modifier.size(16.dp))
                            Text(
                                text = "Showing lines ${preview.slice.startLine}–${preview.slice.endLine} of ${preview.slice.totalLines} (preview truncated to mobile cap).",
                                style = GoatTokens.TabularNumericStyle,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(colors.groupedCard, RoundedCornerShape(12.dp))
                            .horizontalScroll(rememberScrollState())
                            .padding(10.dp),
                        verticalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        for (line in preview.slice.lines) {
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
                    if (preview.slice.hasMore && onLoadMore != null) {
                        OutlinedButton(
                            onClick = onLoadMore,
                            shape = RoundedCornerShape(12.dp),
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
                        ) {
                            Text("Next ${FilesBrowserViewModel.MAX_PREVIEW_WINDOW_LINES} lines", color = colors.foreground)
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
            .background(colors.groupedCard, RoundedCornerShape(12.dp))
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(Icons.Rounded.Warning, contentDescription = null, tint = colors.warning, modifier = Modifier.size(18.dp))
            Text(text = title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        }
        Text(text = detail, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
    }
}
