package si.goat.mobile.features.richcontent.media

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.OpenInNew
import androidx.compose.material.icons.automirrored.rounded.FormatAlignLeft
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.ContentPaste
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material.icons.outlined.TableChart
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material.icons.rounded.ChevronLeft
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.components.GoatMenuGroup
import si.goat.mobile.designsystem.components.GoatMenuItem
import si.goat.mobile.designsystem.l10n.describedAs
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType

/**
 * Lineless top app bar matching RN `FileHeader` / `AttachmentFileScreen.tsx` (`ThreadFile--markdown-readme.png`
 * and `ThreadFile--typescript-source.png`): floating circular `<` back button, left-aligned bold title +
 * muted subtitle, and floating circular trailing action(s) on `colors.screen`.
 */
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
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .heightIn(min = GoatLayout.HeaderHeight)
            .padding(horizontal = 11.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        GoatHeaderCircleButton(
            icon = Icons.Rounded.ChevronLeft,
            contentDescription = stringResource(R.string.action_navigate_up),
            onClick = onBack,
        )

        Column(
            modifier = Modifier.weight(1f),
        ) {
            Text(
                text = title,
                style = GoatType.HeaderTitle,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.semantics { heading() },
            )
            Text(
                text = subtitle,
                style = GoatType.Caption,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }

        trailing()
    }
}

/**
 * Overflow `"File actions"` menu matching RN `AttachmentFileScreen.tsx:157-245` and
 * `ThreadFile--file-actions-menu.png`: floating circular `•••` trigger opening an opaque bordered
 * [GoatMenu] with `"File actions"` header, inline Preview/Source mode section, and monochrome icons.
 */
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
    val previewSelected = activeMode != AttachmentActiveMode.SOURCE
    val menuTitle = stringResource(R.string.files_actions_a11y)
    val pasteInlineLabel = stringResource(R.string.files_paste_inline)
    val previewLabel = stringResource(
        if (renderedMode == AttachmentRenderedMode.TABLE) {
            R.string.files_mode_table
        } else {
            R.string.notes_preview
        },
    )
    val sourceLabel = stringResource(R.string.files_mode_source)
    val wordWrapLabel = stringResource(
        if (wordWrap) R.string.files_disable_word_wrap else R.string.files_enable_word_wrap,
    )
    val copyLabel = stringResource(
        if (textTruncated) R.string.files_copy_preview else R.string.files_copy_contents,
    )
    val shareLabel = stringResource(
        if (sharing) R.string.files_opening_share_sheet else R.string.files_save_or_share,
    )
    val openInViewerLabel = stringResource(R.string.files_open_in_viewer)
    val removeLabel = stringResource(R.string.files_remove_from_draft)

    val modeItems = buildList<GoatMenuItem> {
        if (AttachmentMenuActionId.PREVIEW in actions) {
            add(
                GoatMenuAction(
                    id = "preview",
                    title = previewLabel,
                    icon = if (renderedMode == AttachmentRenderedMode.TABLE) {
                        Icons.Outlined.TableChart
                    } else {
                        Icons.Outlined.Visibility
                    },
                    selected = previewSelected,
                    onClick = { onSelectRendered(true) },
                ),
            )
        }
        if (AttachmentMenuActionId.SOURCE in actions) {
            add(
                GoatMenuAction(
                    id = "source",
                    title = sourceLabel,
                    icon = Icons.Outlined.Description,
                    selected = !previewSelected,
                    onClick = { onSelectRendered(false) },
                ),
            )
        }
    }

    val menuItems = buildList<GoatMenuItem> {
        var modesAdded = false
        for (action in actions) {
            when (action) {
                AttachmentMenuActionId.PASTE_INLINE -> add(
                    GoatMenuAction(
                        id = "paste-inline",
                        title = pasteInlineLabel,
                        icon = Icons.Outlined.ContentPaste,
                        onClick = onPasteInline,
                    ),
                )
                AttachmentMenuActionId.PREVIEW,
                AttachmentMenuActionId.SOURCE,
                -> if (!modesAdded && modeItems.isNotEmpty()) {
                    modesAdded = true
                    add(GoatMenuGroup(id = "modes", items = modeItems, inline = true))
                }
                AttachmentMenuActionId.WORD_WRAP -> add(
                    GoatMenuAction(
                        id = "word-wrap",
                        title = wordWrapLabel,
                        icon = Icons.AutoMirrored.Rounded.FormatAlignLeft,
                        onClick = onToggleWordWrap,
                    ),
                )
                AttachmentMenuActionId.COPY -> add(
                    GoatMenuAction(
                        id = "copy",
                        title = copyLabel,
                        icon = Icons.Outlined.ContentCopy,
                        onClick = onCopy,
                    ),
                )
                AttachmentMenuActionId.SHARE -> add(
                    GoatMenuAction(
                        id = "share",
                        title = shareLabel,
                        icon = Icons.Outlined.Share,
                        enabled = !sharing,
                        onClick = onShare,
                    ),
                )
                AttachmentMenuActionId.OPEN_IN_VIEWER -> add(
                    GoatMenuAction(
                        id = "open-in-viewer",
                        title = openInViewerLabel,
                        icon = Icons.AutoMirrored.Outlined.OpenInNew,
                        enabled = !openingViewer,
                        onClick = onOpenInViewer,
                    ),
                )
                AttachmentMenuActionId.REMOVE_FROM_DRAFT -> add(
                    GoatMenuAction(
                        id = "remove-from-draft",
                        title = removeLabel,
                        icon = Icons.Outlined.DeleteOutline,
                        destructive = true,
                        onClick = onRemoveFromDraft,
                    ),
                )
            }
        }
    }

    Box {
        GoatHeaderCircleButton(
            icon = Icons.Rounded.MoreHoriz,
            contentDescription = menuTitle,
            onClick = { onExpandedChange(true) },
            modifier = Modifier.describedAs(state = stringResource(R.string.b25_a4_menu)),
        )
        GoatMenu(
            expanded = expanded,
            onDismissRequest = { onExpandedChange(false) },
            items = menuItems,
            title = menuTitle,
        )
    }
}
