package si.goat.mobile.features.richcontent.media

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * ZIP archive browser matching RN `features/files/ZipArchiveView.tsx`.
 * Parses [payload] with [readBoundedZipArchive] on a background dispatcher, lists entries with
 * collapsible folders and a live path filter, and previews any tapped entry in-place via
 * [ZipEntryPreviewScreen].
 */
@Composable
internal fun ZipArchiveScreenBody(
    payload: HostMediaPayload,
    fallbackSubtitle: String,
    markdownScope: RichContentScope?,
    draftTarget: AttachmentDraftTarget?,
    onBack: () -> Unit,
    onSaveZip: () -> Unit,
    onRemoveFromDraft: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val dispatchers = LocalAttachmentDispatchers.current
    val defaultAttachmentTitle = stringResource(R.string.files_attachment_default_title)
    var readResult by remember(payload) { mutableStateOf<ZipReadResult?>(null) }
    var selectedEntry by remember(payload) { mutableStateOf<ZipEntryData?>(null) }
    var menuExpanded by remember { mutableStateOf(false) }

    LaunchedEffect(payload) {
        readResult = withContext(dispatchers.default) {
            readBoundedZipArchive(payload.bytes)
        }
    }

    val activeEntry = selectedEntry
    BackHandler(enabled = true) {
        if (activeEntry != null) {
            selectedEntry = null
        } else {
            onBack()
        }
    }

    if (activeEntry != null) {
        ZipEntryPreviewScreen(
            archiveName = payload.name.ifBlank { defaultAttachmentTitle },
            entry = activeEntry,
            markdownScope = markdownScope,
            draftTarget = draftTarget,
            onBack = { selectedEntry = null },
            modifier = modifier,
        )
        return
    }

    val archive = (readResult as? ZipReadResult.Ready)?.archive
    val archiveName = payload.name.ifBlank { defaultAttachmentTitle }
    val sizeBytes = payload.bytes.size.toLong()
    val subtitle = if (archive != null) {
        val countLabel = pluralStringResource(
            R.plurals.files_zip_file_count,
            archive.fileCount,
            archive.fileCount,
        )
        if (sizeBytes > 0L) {
            stringResource(R.string.files_subtitle_with_size, countLabel, formatAttachmentSize(sizeBytes))
        } else {
            countLabel
        }
    } else {
        fallbackSubtitle
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.navigationBars),
    ) {
        AttachmentScreenTopBar(
            title = archiveName,
            subtitle = subtitle,
            onBack = onBack,
            trailing = {
                IconButton(
                    onClick = onSaveZip,
                    modifier = Modifier.size(GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Share,
                        contentDescription = stringResource(R.string.files_zip_save),
                        tint = colors.foreground,
                        modifier = Modifier.size(20.dp),
                    )
                }
                if (onRemoveFromDraft != null) {
                    Box {
                        IconButton(
                            onClick = { menuExpanded = true },
                            modifier = Modifier.size(GoatTokens.MinTouchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.MoreVert,
                                contentDescription = stringResource(R.string.files_zip_actions_a11y),
                                tint = colors.foreground,
                                modifier = Modifier.size(22.dp),
                            )
                        }
                        DropdownMenu(
                            expanded = menuExpanded,
                            onDismissRequest = { menuExpanded = false },
                            containerColor = colors.card,
                        ) {
                            DropdownMenuItem(
                                text = {
                                    Text(
                                        stringResource(R.string.files_remove_from_draft),
                                        color = colors.danger,
                                    )
                                },
                                onClick = {
                                    menuExpanded = false
                                    onRemoveFromDraft()
                                },
                            )
                        }
                    }
                }
            },
        )

        HorizontalDivider(color = colors.border, thickness = GoatTokens.BorderWidth)

        Box(modifier = Modifier.fillMaxWidth().weight(1f)) {
            val saveZipHint = stringResource(R.string.files_zip_save_hint)
            when (val result = readResult) {
                null -> AttachmentLoadingState(message = stringResource(R.string.files_zip_opening))

                ZipReadResult.TooLarge -> AttachmentMessageState(
                    title = stringResource(R.string.files_zip_too_large_title),
                    detail = stringResource(
                        R.string.files_zip_too_large_detail,
                        formatAttachmentSize(ARCHIVE_MAX_BYTES),
                        saveZipHint,
                    ),
                    actionLabel = stringResource(R.string.files_zip_save),
                    onAction = onSaveZip,
                )

                is ZipReadResult.Corrupt -> AttachmentMessageState(
                    title = stringResource(R.string.files_zip_corrupt_title),
                    detail = stringResource(
                        R.string.files_zip_corrupt_detail,
                        result.resolveReason(context.resources),
                        saveZipHint,
                    ),
                    actionLabel = stringResource(R.string.files_zip_save),
                    onAction = onSaveZip,
                )

                is ZipReadResult.Ready -> ZipArchiveTreeList(
                    archive = result.archive,
                    onOpenEntry = { selectedEntry = it },
                )
            }
        }
    }
}

@Composable
private fun ZipArchiveTreeList(
    archive: ZipArchiveData,
    onOpenEntry: (ZipEntryData) -> Unit,
) {
    val colors = GoatTheme.colors
    var query by remember(archive) { mutableStateOf("") }
    var collapsed by remember(archive) { mutableStateOf<Set<String>>(emptySet()) }
    val tree = remember(archive) { buildZipTree(archive.entries) }
    val rows = remember(tree, collapsed, query) { flattenZipTree(tree, collapsed, query) }
    val filterPlaceholder = pluralStringResource(
        R.plurals.files_zip_filter_placeholder,
        archive.fileCount,
        archive.fileCount,
    )
    val filterA11y = stringResource(R.string.files_zip_filter_a11y)
    val clearFilterLabel = stringResource(R.string.files_zip_clear_filter)

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.screen),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 10.dp)
                .heightIn(min = 40.dp)
                .clip(RoundedCornerShape(10.dp))
                .background(colors.groupedCard)
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                imageVector = Icons.Rounded.Search,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(16.dp),
            )
            Box(modifier = Modifier.weight(1f)) {
                if (query.isEmpty()) {
                    Text(
                        text = filterPlaceholder,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                    )
                }
                BasicTextField(
                    value = query,
                    onValueChange = { query = it },
                    singleLine = true,
                    textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.foreground),
                    cursorBrush = SolidColor(colors.focus),
                    modifier = Modifier
                        .fillMaxWidth()
                        .semantics { contentDescription = filterA11y },
                )
            }
            if (query.isNotEmpty()) {
                IconButton(
                    onClick = { query = "" },
                    modifier = Modifier.size(32.dp),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Close,
                        contentDescription = clearFilterLabel,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
        }

        if (rows.isEmpty()) {
            if (query.isNotBlank()) {
                AttachmentMessageState(
                    title = stringResource(R.string.files_zip_no_match_title, query.trim()),
                    detail = stringResource(R.string.files_zip_no_match_detail),
                    actionLabel = clearFilterLabel,
                    onAction = { query = "" },
                    modifier = Modifier.weight(1f),
                )
            } else {
                AttachmentMessageState(
                    title = stringResource(R.string.files_zip_empty_title),
                    detail = stringResource(R.string.files_zip_empty_detail),
                    modifier = Modifier.weight(1f),
                )
            }
        } else {
            LazyColumn(
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f),
                contentPadding = PaddingValues(bottom = 8.dp),
            ) {
                items(
                    items = rows,
                    key = { row -> "${if (row.node.entry != null) "f" else "d"}:${row.node.path}" },
                ) { row ->
                    val isCollapsed = row.node.path in collapsed
                    ZipTreeRowItem(
                        row = row,
                        isCollapsed = isCollapsed,
                        onToggle = { path ->
                            collapsed = if (path in collapsed) collapsed - path else collapsed + path
                        },
                        onOpen = onOpenEntry,
                    )
                }
            }
        }
    }
}

@Composable
private fun ZipTreeRowItem(
    row: ZipTreeRow,
    isCollapsed: Boolean,
    onToggle: (String) -> Unit,
    onOpen: (ZipEntryData) -> Unit,
) {
    val colors = GoatTheme.colors
    val entry = row.node.entry
    val folderLabel = if (entry == null) zipFolderLabel(row.node.label) else null
    val startPadding = (8 + row.depth * 18).dp
    val trailingText = when {
        entry != null -> formatAttachmentSize(entry.sizeBytes)
        isCollapsed -> pluralStringResource(
            R.plurals.files_zip_file_count,
            row.node.fileCount,
            row.node.fileCount,
        )
        else -> ""
    }
    val rowA11y = entry?.path ?: stringResource(R.string.files_zip_folder_a11y, row.node.path)
    val folderStateA11y = stringResource(
        if (isCollapsed) R.string.rich_details_collapsed else R.string.rich_details_expanded,
    )

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 8.dp)
            .clip(RoundedCornerShape(8.dp))
            .clickable(role = Role.Button) {
                if (entry != null) onOpen(entry) else onToggle(row.node.path)
            }
            .heightIn(min = GoatTokens.MinTouchTarget)
            .padding(start = startPadding, end = 10.dp, top = 6.dp, bottom = 6.dp)
            .semantics {
                contentDescription = rowA11y
                if (entry == null) {
                    stateDescription = folderStateA11y
                }
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Box(
            modifier = Modifier.width(16.dp),
            contentAlignment = Alignment.Center,
        ) {
            if (entry == null) {
                Icon(
                    imageVector = if (isCollapsed) {
                        Icons.AutoMirrored.Rounded.KeyboardArrowRight
                    } else {
                        Icons.Rounded.KeyboardArrowDown
                    },
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
        Icon(
            imageVector = if (entry == null) Icons.Outlined.Folder else attachmentFileIcon(entry.name, entry.mimeType),
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(18.dp),
        )
        if (folderLabel != null) {
            Text(
                text = buildAnnotatedString {
                    if (folderLabel.prefix.isNotEmpty()) {
                        withStyle(SpanStyle(color = colors.foregroundMuted)) {
                            append(folderLabel.prefix)
                        }
                    }
                    withStyle(SpanStyle(color = colors.foreground)) {
                        append(folderLabel.name)
                    }
                },
                style = MaterialTheme.typography.bodyMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
        } else {
            Text(
                text = row.node.label,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
        }
        if (trailingText.isNotEmpty()) {
            Text(
                text = trailingText,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                maxLines = 1,
            )
        }
    }
}
