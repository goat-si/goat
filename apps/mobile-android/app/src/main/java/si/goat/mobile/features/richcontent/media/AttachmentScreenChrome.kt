package si.goat.mobile.features.richcontent.media

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/** Android top app bar matching RN `AndroidScreenHeader` in `AttachmentFileScreen.tsx`. */
@Composable
internal fun AttachmentScreenTopBar(
    title: String,
    subtitle: String,
    onBack: () -> Unit,
    trailing: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.card)
            .windowInsetsPadding(WindowInsets.statusBars)
            .heightIn(min = GoatTokens.HeaderRowHeight)
            .padding(horizontal = 4.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(
            onClick = onBack,
            modifier = Modifier.size(GoatTokens.MinTouchTarget),
        ) {
            Icon(
                imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                contentDescription = "Navigate up",
                tint = colors.foreground,
                modifier = Modifier.size(22.dp),
            )
        }

        Column(
            modifier = Modifier
                .weight(1f)
                .padding(horizontal = 4.dp),
        ) {
            Text(
                text = title,
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.semantics { heading() },
            )
            Text(
                text = subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }

        trailing()
    }
}

/** Overflow `"File actions"` menu matching RN `AttachmentFileScreen.tsx:157-245`. */
@Composable
internal fun AttachmentOverflowMenu(
    expanded: Boolean,
    onExpandedChange: (Boolean) -> Unit,
    actions: List<AttachmentMenuActionId>,
    renderedMode: AttachmentRenderedMode?,
    activeMode: AttachmentActiveMode,
    wordWrap: Boolean,
    textTruncated: Boolean,
    sharing: Boolean,
    openingViewer: Boolean,
    onPasteInline: () -> Unit,
    onSelectRendered: (Boolean) -> Unit,
    onToggleWordWrap: () -> Unit,
    onCopy: () -> Unit,
    onShare: () -> Unit,
    onOpenInViewer: () -> Unit,
    onRemoveFromDraft: () -> Unit,
) {
    val colors = GoatTheme.colors
    val previewSelected = activeMode != AttachmentActiveMode.SOURCE
    Box {
        IconButton(
            onClick = { onExpandedChange(true) },
            modifier = Modifier.size(GoatTokens.MinTouchTarget),
        ) {
            Icon(
                imageVector = Icons.Rounded.MoreVert,
                contentDescription = "File actions",
                tint = colors.foreground,
                modifier = Modifier.size(22.dp),
            )
        }

        DropdownMenu(
            expanded = expanded,
            onDismissRequest = { onExpandedChange(false) },
            containerColor = colors.card,
        ) {
            actions.forEach { action ->
                when (action) {
                    AttachmentMenuActionId.PASTE_INLINE -> DropdownMenuItem(
                        text = { Text("Paste inline", color = colors.foreground) },
                        onClick = {
                            onExpandedChange(false)
                            onPasteInline()
                        },
                    )
                    AttachmentMenuActionId.PREVIEW -> DropdownMenuItem(
                        text = {
                            Text(
                                text = if (renderedMode == AttachmentRenderedMode.TABLE) "Table" else "Preview",
                                color = colors.foreground,
                            )
                        },
                        trailingIcon = if (previewSelected) {
                            {
                                Icon(
                                    imageVector = Icons.Rounded.Check,
                                    contentDescription = null,
                                    tint = colors.foreground,
                                    modifier = Modifier.size(18.dp),
                                )
                            }
                        } else {
                            null
                        },
                        onClick = {
                            onExpandedChange(false)
                            onSelectRendered(true)
                        },
                    )
                    AttachmentMenuActionId.SOURCE -> {
                        DropdownMenuItem(
                            text = { Text("Source", color = colors.foreground) },
                            trailingIcon = if (!previewSelected) {
                                {
                                    Icon(
                                        imageVector = Icons.Rounded.Check,
                                        contentDescription = null,
                                        tint = colors.foreground,
                                        modifier = Modifier.size(18.dp),
                                    )
                                }
                            } else {
                                null
                            },
                            onClick = {
                                onExpandedChange(false)
                                onSelectRendered(false)
                            },
                        )
                        HorizontalDivider(color = colors.divider)
                    }
                    AttachmentMenuActionId.WORD_WRAP -> DropdownMenuItem(
                        text = {
                            Text(
                                text = if (wordWrap) "Disable word wrap" else "Enable word wrap",
                                color = colors.foreground,
                            )
                        },
                        onClick = {
                            onExpandedChange(false)
                            onToggleWordWrap()
                        },
                    )
                    AttachmentMenuActionId.COPY -> DropdownMenuItem(
                        text = {
                            Text(
                                text = if (textTruncated) "Copy preview" else "Copy contents",
                                color = colors.foreground,
                            )
                        },
                        onClick = {
                            onExpandedChange(false)
                            onCopy()
                        },
                    )
                    AttachmentMenuActionId.SHARE -> DropdownMenuItem(
                        text = {
                            Text(
                                text = if (sharing) "Opening share sheet\u2026" else "Save or share",
                                color = colors.foreground,
                            )
                        },
                        enabled = !sharing,
                        onClick = {
                            onExpandedChange(false)
                            onShare()
                        },
                    )
                    AttachmentMenuActionId.OPEN_IN_VIEWER -> DropdownMenuItem(
                        text = { Text("Open in file viewer", color = colors.foreground) },
                        enabled = !openingViewer,
                        onClick = {
                            onExpandedChange(false)
                            onOpenInViewer()
                        },
                    )
                    AttachmentMenuActionId.REMOVE_FROM_DRAFT -> DropdownMenuItem(
                        text = { Text("Remove from draft", color = colors.danger) },
                        onClick = {
                            onExpandedChange(false)
                            onRemoveFromDraft()
                        },
                    )
                }
            }
        }
    }
}
