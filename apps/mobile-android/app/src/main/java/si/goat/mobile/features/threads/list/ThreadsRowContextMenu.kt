package si.goat.mobile.features.threads.list

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.CallSplit
import androidx.compose.material.icons.automirrored.outlined.Undo
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.AccountTree
import androidx.compose.material.icons.outlined.Archive
import androidx.compose.material.icons.outlined.ArrowDownward
import androidx.compose.material.icons.outlined.ArrowUpward
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.CreateNewFolder
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Drafts
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.FolderOff
import androidx.compose.material.icons.outlined.MarkEmailUnread
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material.icons.outlined.StopCircle
import androidx.compose.material.icons.outlined.SwapVert
import androidx.compose.material.icons.outlined.Timer
import androidx.compose.material.icons.outlined.VerticalAlignTop
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

internal fun ThreadRowActionIcon.toImageVector(): ImageVector = when (this) {
    ThreadRowActionIcon.CHECK -> Icons.Outlined.Check
    ThreadRowActionIcon.UNSETTLE -> Icons.AutoMirrored.Outlined.Undo
    ThreadRowActionIcon.ARCHIVE -> Icons.Outlined.Archive
    ThreadRowActionIcon.CLOCK -> Icons.Outlined.Schedule
    ThreadRowActionIcon.STOP -> Icons.Outlined.StopCircle
    ThreadRowActionIcon.MARK_READ -> Icons.Outlined.Drafts
    ThreadRowActionIcon.MARK_UNREAD -> Icons.Outlined.MarkEmailUnread
    ThreadRowActionIcon.PIN -> Icons.Outlined.PushPin
    ThreadRowActionIcon.UNPIN -> Icons.Outlined.PushPin
    ThreadRowActionIcon.MOVE_UP -> Icons.Outlined.ArrowUpward
    ThreadRowActionIcon.MOVE_DOWN -> Icons.Outlined.ArrowDownward
    ThreadRowActionIcon.RENAME -> Icons.Outlined.Edit
    ThreadRowActionIcon.REGENERATE -> Icons.Outlined.Refresh
    ThreadRowActionIcon.TURN_INTO_PROJECT -> Icons.Outlined.CreateNewFolder
    ThreadRowActionIcon.AUTO_SETTLE -> Icons.Outlined.Timer
    ThreadRowActionIcon.DELETE -> Icons.Outlined.DeleteOutline
    ThreadRowActionIcon.COPY -> Icons.Outlined.ContentCopy
    ThreadRowActionIcon.BRANCH -> Icons.Outlined.Edit
    ThreadRowActionIcon.FORK -> Icons.AutoMirrored.Outlined.CallSplit
    ThreadRowActionIcon.MOVE_UNDER -> Icons.Outlined.AccountTree
    ThreadRowActionIcon.MOVE_TO_PROJECT -> Icons.Outlined.Folder
    ThreadRowActionIcon.MOVE_TO_TOP -> Icons.Outlined.VerticalAlignTop
    ThreadRowActionIcon.GROUP -> Icons.Outlined.Folder
    ThreadRowActionIcon.REMOVE_FROM_GROUP -> Icons.Outlined.FolderOff
    ThreadRowActionIcon.ARRANGE -> Icons.Outlined.SwapVert
}

@Composable
private fun ThreadRowMenuEntry.label(): String = titleRes?.let { stringResource(it, title) } ?: if (titleIsName) title else appCopy()(title)

/**
 * Material 3 long-press context menu with drill-in submenus matching RN `ThreadRowMenu`
 * (`features/threads/thread-list-v2-items.tsx:690-830,1371-1430`, `thread-list-v2-menu-actions.ts`).
 */
@Composable
internal fun ThreadRowContextMenu(
    expanded: Boolean,
    entries: List<ThreadRowMenuEntry>,
    onDismiss: () -> Unit,
    onAction: (ThreadRowAction) -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    if (entries.isEmpty()) return
    val colors = GoatTheme.colors
    var activeSubmenu by remember { mutableStateOf<ThreadRowMenuEntry?>(null) }

    LaunchedEffect(expanded) {
        if (!expanded) activeSubmenu = null
    }

    DropdownMenu(
        expanded = expanded,
        onDismissRequest = {
            activeSubmenu = null
            onDismiss()
        },
        containerColor = colors.card,
        shape = RoundedCornerShape(14.dp),
        modifier = modifier,
    ) {
        val submenu = activeSubmenu
        if (submenu != null) {
            DropdownMenuItem(
                text = {
                    Text(
                        text = submenu.label(),
                        style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                },
                leadingIcon = {
                    Icon(
                        imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowLeft,
                        contentDescription = tr("Back"),
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(18.dp),
                    )
                },
                onClick = { activeSubmenu = null },
            )
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            submenu.children.forEach { child ->
                ThreadRowMenuEntryItem(
                    entry = child,
                    onClick = {
                        activeSubmenu = null
                        onDismiss()
                        child.action?.let(onAction)
                    },
                )
            }
        } else {
            entries.forEach { entry ->
                ThreadRowMenuEntryItem(
                    entry = entry,
                    onClick = {
                        if (entry.children.isNotEmpty()) {
                            activeSubmenu = entry
                        } else {
                            onDismiss()
                            entry.action?.let(onAction)
                        }
                    },
                )
            }
        }
    }
}

/**
 * Snooze preset dropdown anchored to the revealed swipe `Snooze` action button
 * (`features/threads/thread-list-v2-items.tsx:950-960`).
 */
@Composable
internal fun ThreadSnoozeDropdownMenu(
    expanded: Boolean,
    entries: List<ThreadRowMenuEntry>,
    onDismiss: () -> Unit,
    onAction: (ThreadRowAction) -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    if (entries.isEmpty()) return
    val colors = GoatTheme.colors
    DropdownMenu(
        expanded = expanded,
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        shape = RoundedCornerShape(14.dp),
        modifier = modifier,
    ) {
        DropdownMenuItem(
            text = {
                Text(
                    text = tr("Snooze until"),
                    style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foregroundMuted,
                )
            },
            enabled = false,
            onClick = {},
        )
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
        entries.forEach { entry ->
            ThreadRowMenuEntryItem(
                entry = entry,
                onClick = {
                    onDismiss()
                    entry.action?.let(onAction)
                },
            )
        }
    }
}

@Composable
private fun ThreadRowMenuEntryItem(
    entry: ThreadRowMenuEntry,
    onClick: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val titleColor = when {
        entry.disabled -> colors.foregroundTertiary
        entry.destructive -> colors.danger
        else -> colors.foreground
    }
    val iconColor = when {
        entry.disabled -> colors.foregroundTertiary
        entry.destructive -> colors.danger
        else -> colors.foregroundMuted
    }
    DropdownMenuItem(
        text = {
            Column {
                Text(
                    text = entry.label(),
                    style = MaterialTheme.typography.bodyMedium,
                    color = titleColor,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (!entry.subtitle.isNullOrBlank()) {
                    Text(
                        text = tr.phrase(entry.subtitle),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        },
        leadingIcon = entry.icon?.let { icon ->
            {
                Icon(
                    imageVector = icon.toImageVector(),
                    contentDescription = null,
                    tint = iconColor,
                    modifier = Modifier.size(18.dp),
                )
            }
        },
        trailingIcon = when {
            entry.children.isNotEmpty() -> {
                {
                    Icon(
                        imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
            entry.checked -> {
                {
                    Icon(
                        imageVector = Icons.Outlined.Check,
                        contentDescription = tr("Selected"),
                        tint = colors.foreground,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
            else -> null
        },
        enabled = !entry.disabled,
        onClick = onClick,
    )
}
