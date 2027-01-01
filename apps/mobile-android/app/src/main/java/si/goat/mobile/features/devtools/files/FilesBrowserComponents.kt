package si.goat.mobile.features.devtools.files

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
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
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
import androidx.compose.material.icons.outlined.CreateNewFolder
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.FolderOpen
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.l10n.describedAs
import si.goat.mobile.designsystem.l10n.filesCopy
import si.goat.mobile.features.devtools.FileEntryKind
import si.goat.mobile.features.devtools.FilePreviewResult
import si.goat.mobile.features.devtools.FileTreeEntryItem
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.goatFloatingSurface
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.icon

/**
 * RN `FilesBrowserHeader` (`ThreadFiles--default-fixture-repo.png`) 1:1 header chrome:
 * floating circular `<` back button, left-aligned `"Files"` + project/repo subtitle,
 * and a trailing circular `folder-plus` (`New folder`) button with zero bottom divider.
 */
@Composable
fun FilesBrowserHeader(
    subtitle: String?,
    onBack: () -> Unit,
    onNewFolder: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatLayout.HeaderHeight)
            .padding(horizontal = 11.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        GoatHeaderCircleButton(
            icon = Icons.AutoMirrored.Rounded.KeyboardArrowLeft,
            contentDescription = stringResource(R.string.library_rn_d894f6cb29f7a3ea),
            onClick = onBack,
        )

        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(1.dp),
        ) {
            Text(
                text = stringResource(R.string.library_rn_cba3e832ece50257),
                style = GoatType.HeaderTitle,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.semantics { heading() },
            )
            if (!subtitle.isNullOrBlank()) {
                Text(
                    text = subtitle,
                    style = GoatType.Caption,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }

        if (onNewFolder != null) {
            GoatHeaderCircleButton(
                icon = Icons.Outlined.CreateNewFolder,
                contentDescription = stringResource(R.string.b33_l7_folder_new),
                onClick = onNewFolder,
            )
        }
    }
}

/**
 * Bottom floating pill search bar matching `ThreadFiles--default-fixture-repo.png`:
 * elevated pill surface with leading magnifying glass icon and `"Search files"` placeholder.
 * Preserves `"Search workspace files"` contentDescription for accessibility & walk checks.
 */
@Composable
fun FilesFloatingBottomSearchBar(
    query: String,
    onQueryChange: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 20.dp, vertical = 12.dp),
        contentAlignment = Alignment.Center,
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 50.dp)
                .goatFloatingSurface(colors = colors, shape = CircleShape)
                .padding(start = 18.dp, end = 8.dp, top = 6.dp, bottom = 6.dp)
                .describedAs(stringResource(R.string.label_search_files)),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(
                imageVector = Icons.Rounded.Search,
                contentDescription = null,
                tint = colors.icon,
                modifier = Modifier.size(20.dp),
            )
            BasicTextField(
                value = query,
                onValueChange = onQueryChange,
                singleLine = true,
                textStyle = GoatType.Input.copy(color = colors.foreground),
                cursorBrush = SolidColor(colors.focus),
                modifier = Modifier.weight(1f),
                decorationBox = { inner ->
                    Box(contentAlignment = Alignment.CenterStart) {
                        if (query.isEmpty()) {
                            Text(
                                text = stringResource(R.string.library_bot_67e51fb7f3d0c0c0),
                                style = GoatType.Input,
                                color = colors.foregroundTertiary,
                            )
                        }
                        inner()
                    }
                },
            )
            if (query.isNotEmpty()) {
                IconButton(
                    onClick = { onQueryChange("") },
                    modifier = Modifier.size(36.dp),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Close,
                        contentDescription = stringResource(R.string.threads_clear_search),
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
        }
    }
}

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
                    text = if (crumb.path.isEmpty()) filesCopy()(crumb.title) else crumb.title,
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = if (isLast) FontWeight.SemiBold else FontWeight.Normal,
                    color = if (isLast) colors.foreground else colors.foregroundMuted,
                )
            }
        }
    }
}

/**
 * Airy borderless file/directory tree row matching RN `FileTreeBrowser.tsx` and
 * `ThreadFiles--default-fixture-repo.png` 1:1 (leading disclosure chevron + outline folder for
 * directories; leading spacer + semantic file-type glyph like green `M↓` for Markdown files).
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
    val indentDp = (maxOf(0, entry.depth - baseDepth) * 18).dp
    val isDir = entry.kind == FileEntryKind.DIRECTORY
    val rowBg = if (selected) colors.navSelectedIndicator else Color.Transparent

    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 8.dp)
            .clip(RoundedCornerShape(12.dp))
            .background(rowBg)
            .heightIn(min = GoatTokens.MinTouchTarget)
            .describedAs(state = if (isDir) stringResource(if (entry.expanded) R.string.rich_details_expanded else R.string.rich_details_collapsed) else null)
            .semantics { this.selected = selected }
            .clickable(onClick = onTap)
            .padding(start = 8.dp + indentDp, end = 8.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (isDir) {
            Icon(
                imageVector = if (entry.expanded) Icons.Rounded.KeyboardArrowDown else Icons.Rounded.KeyboardArrowRight,
                contentDescription = null,
                tint = colors.foregroundTertiary,
                modifier = Modifier.size(16.dp),
            )
            Icon(
                imageVector = if (entry.expanded) Icons.Outlined.FolderOpen else Icons.Outlined.Folder,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(19.dp),
            )
        } else {
            Spacer(modifier = Modifier.width(16.dp))
            FileEntryTypeGlyph(name = entry.name)
        }

        Text(
            text = entry.name,
            style = GoatType.RowTitle.copy(
                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
            ),
            color = when {
                selected -> colors.foreground
                entry.ignored -> colors.foregroundTertiary
                else -> colors.foreground
            },
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        LocalFileGitStatus.current.mark(entry)?.let { FileGitMarkText(it) }

        if (isDir && onNavigateIntoDirectory != null && entry.expanded) {
            IconButton(
                onClick = onNavigateIntoDirectory,
                modifier = Modifier.size(36.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.ChevronRight,
                    contentDescription = stringResource(R.string.label_open_folder, entry.name),
                    tint = colors.foregroundTertiary,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
    }
}

/**
 * Semantic file-type glyph matching RN `PierreEntryIcon` (e.g. green `M↓` for Markdown in
 * `ThreadFiles--default-fixture-repo.png`, concise monochrome/semantic badges for source files).
 */
@Composable
fun FileEntryTypeGlyph(
    name: String,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val ext = name.substringAfterLast('.', "").lowercase()
    val badge: Pair<String, Color>? = when (ext) {
        "md", "mdx", "markdown" -> "M↓" to colors.diffAddForeground
        "kt", "kts" -> "K" to colors.prMerged
        "ts", "tsx" -> "TS" to colors.focus
        "js", "jsx", "mjs", "cjs" -> "JS" to colors.warning
        "rs" -> "RS" to colors.warning
        "swift" -> "SW" to colors.attention
        "json", "yaml", "yml", "toml" -> "{}" to colors.foregroundMuted
        else -> null
    }
    Box(
        modifier = modifier.width(20.dp),
        contentAlignment = Alignment.Center,
    ) {
        if (badge != null) {
            Text(
                text = badge.first,
                style = MaterialTheme.typography.labelMedium.copy(
                    fontSize = 12.sp,
                    fontWeight = FontWeight.Bold,
                    letterSpacing = (-0.4).sp,
                ),
                color = badge.second,
                maxLines = 1,
            )
        } else {
            Icon(
                imageVector = Icons.Rounded.Description,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(18.dp),
            )
        }
    }
}

/**
 * Raised preview hero card with two-way pagination (`Previous 200 lines` / `Next 200 lines`)
 * and zero nested bordered sub-cards (PHIL-01, PHIL-04 invariant pagination silhouette).
 */
@Composable
internal fun FilePreviewPanelCard(
    preview: FilePreviewResult,
    onClose: () -> Unit,
    onLoadPrevious: (() -> Unit)?,
    onLoadMore: (() -> Unit)?,
    modifier: Modifier = Modifier,
    highlightedLine: Int? = null,
    richMediaState: WorkspaceRichMediaState = WorkspaceRichMediaState.Idle,
    onRetryRichMedia: (() -> Unit)? = null,
    /** The whole file, when the host sent it; [preview] holds one page of its lines. */
    fileText: WorkspaceFileText? = null,
    /** Edit, find and go to line; null where the whole text is not here. */
    tools: FilePreviewTools? = null,
) {
    val colors = GoatTheme.colors
    var wordWrap by rememberSaveable { mutableStateOf(false) }
    val richKind = remember(preview.meta.path) { WorkspaceFileRichSupport.classify(preview.meta.path) }
    val rendersText = WorkspaceFileRichSupport.supportsRichTextRender(richKind) && highlightedLine == null && tools?.find == null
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
                    val metaSuffix = if (preview.meta.totalLines > 0) " · " + filesCopy()("${preview.meta.totalLines} lines") else ""
                    Text(
                        text = "${preview.syntaxHint.uppercase()} · ${formatByteSize(preview.meta.totalBytes)}$metaSuffix",
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                    )
                }
                FileSourceMenu(
                    path = preview.meta.path,
                    contents = remember(preview, fileText) { copyableText(preview, fileText) },
                    truncated = fileText?.truncated == true,
                    wordWrap = wordWrap,
                    onToggleWordWrap = if (preview.slice != null) { { wordWrap = !wordWrap } } else null,
                    tools = tools,
                )
                IconButton(onClick = onClose, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Icon(Icons.Rounded.Close, contentDescription = stringResource(R.string.label_close_preview), tint = colors.foregroundMuted)
                }
            }
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

            when {
                richMediaState is WorkspaceRichMediaState.Ready -> WorkspaceRichBinaryPreviewBody(
                    kind = richMediaState.kind,
                    payload = richMediaState.payload,
                    onRetry = { onRetryRichMedia?.invoke() },
                )
                richMediaState is WorkspaceRichMediaState.Loading -> WorkspaceRichMediaLoadingNotice()
                richMediaState is WorkspaceRichMediaState.Failed -> WorkspaceRichMediaErrorNotice(
                    message = richMediaState.message,
                    onRetry = { onRetryRichMedia?.invoke() },
                )
                preview.slice == null && !preview.isBinaryBlocked && fileText != null && rendersText -> RenderedFileText(richKind, preview, fileText) {
                    OversizedNotice(preview)
                }
                preview.isBinaryBlocked -> FailClosedPreviewNotice(
                    title = filesCopy()("Binary file preview blocked"),
                    detail = filesCopy()("Binary content (${formatByteSize(preview.meta.totalBytes)}) is withheld fail-closed to keep the viewer safe and responsive."),
                )
                preview.isOversizedBlocked -> OversizedNotice(preview)
                preview.slice != null -> {
                    val slice = preview.slice
                    val sourceBlock: @Composable () -> Unit = {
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
                                    text = stringResource(R.string.label_lines_of, slice.startLine, slice.endLine, slice.totalLines),
                                    style = GoatTokens.TabularNumericStyle,
                                    color = colors.foregroundMuted,
                                )
                            }
                            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                        }
                        FileSourceLines(preview.meta.path, slice.lines, highlightedLine, wordWrap, tools?.find?.match)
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
                                        text = stringResource(R.string.label_previous_lines, FilesBrowserViewModel.MAX_PREVIEW_WINDOW_LINES),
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
                                        text = stringResource(R.string.label_next_lines, FilesBrowserViewModel.MAX_PREVIEW_WINDOW_LINES),
                                        color = if (canNext) colors.foreground else colors.foregroundTertiary,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                            }
                        }
                    }
                    if (rendersText) {
                        val whole = fileText ?: WorkspaceFileText(slice.lines.joinToString("\n") { it.text }, preview.meta.truncated || slice.hasMore)
                        RenderedFileText(richKind, preview, whole, sourceBlock)
                    } else {
                        sourceBlock()
                    }
                }
            }
        }
    }
}

@Composable
private fun RenderedFileText(
    kind: WorkspaceFileRichKind,
    preview: FilePreviewResult,
    file: WorkspaceFileText,
    source: @Composable () -> Unit,
) {
    val part = remember(file) { renderedPart(file) }
    WorkspaceRichTextPreviewBody(
        kind = kind,
        path = preview.meta.path,
        text = part.text,
        truncatedNotice = if (part.truncated) stringResource(R.string.b22_files_rendered_part) else null,
        sourceContent = source,
    )
}

@Composable
private fun OversizedNotice(preview: FilePreviewResult) = FailClosedPreviewNotice(
    title = filesCopy()("File exceeds mobile preview limit"),
    detail = filesCopy()("This file is ${formatByteSize(preview.meta.totalBytes)}, exceeding the ${formatByteSize(preview.meta.maxPreviewBytes)} safety cap. Inspect it in Terminal or on the host."),
)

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
