package si.goat.mobile.ui.features.thread

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.CallMerge
import androidx.compose.material.icons.automirrored.rounded.Chat
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
import androidx.compose.material.icons.rounded.AccountTree
import androidx.compose.material.icons.rounded.Archive
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.Dashboard
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.SmartToy
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.ui.components.GoatHeaderCircleButton
import si.goat.mobile.ui.components.GoatHeaderMenuButton
import si.goat.mobile.ui.components.GoatHeaderTitle
import si.goat.mobile.ui.components.GoatMenuAction
import si.goat.mobile.ui.theme.GoatLayout
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatType

// Space between a 48dp touch slot edge and the 38dp floating circle inside it (matches GoatHeader.kt).
private val HeaderSlotInset = (GoatLayout.MinTouchTarget - GoatLayout.HeaderActionButtonSize) / 2

/**
 * Thread detail header shaped after the native iOS thread header with RN Android behaviour:
 * - Floating circular buttons from [GoatHeaderCircleButton] and [GoatHeaderMenuButton] (lane A4).
 * - Two-line title ([GoatHeaderTitle]) and muted caption subtitle; collapses to one row while the
 *   composer IME is active (`compact = true`, RN `AndroidScreenHeader.tsx:237-256`).
 * - Width-budgeted direct icon actions merged with "Thread actions" in the anchored overflow menu
 *   (`headerMenu.android.ts:83-254`).
 * - Edge-to-edge [windowInsets] (status bars by default) and zero bottom border (`ThreadHeader.tsx:239`).
 */
@Composable
fun ThreadHeaderBar(
    title: String,
    subtitle: String?,
    onNavigateBack: (() -> Unit)?,
    directActions: List<ThreadHeaderAction>,
    menuItems: List<ThreadActionsMenuItem>,
    modifier: Modifier = Modifier,
    compact: Boolean = false,
    windowInsets: WindowInsets = WindowInsets.statusBars,
) {
    val colors = GoatTheme.colors
    val fontScale = LocalDensity.current.fontScale
    val hasLeading = onNavigateBack != null
    val hasMenu = menuItems.isNotEmpty()

    BoxWithConstraints(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.screen)
            .windowInsetsPadding(windowInsets),
    ) {
        val budget = AndroidHeaderActionBudget(
            widthDp = maxWidth.value,
            leadingSlotCount = if (hasLeading) 1 else 0,
            trailingSlotCount = if (hasMenu) 1 else 0,
            fontScale = fontScale,
            slotWidthDp = GoatLayout.MinTouchTarget.value.toInt(),
            hasOverflowMenu = hasMenu,
        )
        val split = splitAndroidHeaderActions(directActions, budget)
        val mergedOverflow = mergeAndroidHeaderOverflowMenu(
            overflowActions = split.overflowActions,
            menuTitle = THREAD_ACTIONS_MENU_TITLE,
            menuItems = menuItems,
        )

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatLayout.HeaderHeight)
                .padding(
                    horizontal = GoatLayout.ScreenHorizontalPadding - HeaderSlotInset,
                    vertical = 4.dp,
                ),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            if (onNavigateBack != null) {
                GoatHeaderCircleButton(
                    icon = Icons.AutoMirrored.Rounded.ArrowBack,
                    contentDescription = stringResource(R.string.action_back),
                    onClick = onNavigateBack,
                )
            }

            ThreadHeaderTitleBlock(
                title = title,
                subtitle = subtitle,
                compact = compact,
                modifier = Modifier
                    .weight(1f)
                    .padding(
                        start = if (hasLeading) 4.dp else HeaderSlotInset,
                        end = 4.dp,
                    ),
            )

            if (split.visibleActions.isNotEmpty() || mergedOverflow != null) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    for (action in split.visibleActions) {
                        GoatHeaderCircleButton(
                            icon = action.icon.toImageVector(),
                            contentDescription = action.accessibilityLabel,
                            onClick = action.onClick,
                            enabled = !action.disabled && !action.loading,
                            selected = action.selected,
                            destructive = action.destructive,
                        )
                    }
                    if (mergedOverflow != null) {
                        GoatHeaderMenuButton(
                            icon = Icons.Rounded.MoreHoriz,
                            contentDescription = mergedOverflow.accessibilityLabel,
                            title = mergedOverflow.title,
                            items = mergedOverflow.items.map { it.toGoatMenuAction() },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun ThreadHeaderTitleBlock(
    title: String,
    subtitle: String?,
    compact: Boolean,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val cleanSubtitle = subtitle?.takeIf { it.isNotBlank() }
    when {
        cleanSubtitle == null -> GoatHeaderTitle(text = title, modifier = modifier)
        compact -> Row(
            modifier = modifier,
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            GoatHeaderTitle(
                text = title,
                modifier = Modifier.weight(1f, fill = false),
            )
            Text(
                text = cleanSubtitle,
                style = GoatType.Caption,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
        }
        else -> Column(
            modifier = modifier,
            verticalArrangement = Arrangement.Center,
        ) {
            GoatHeaderTitle(text = title)
            Text(
                text = cleanSubtitle,
                style = GoatType.Caption,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

private fun ThreadHeaderIcon.toImageVector(): ImageVector = when (this) {
    ThreadHeaderIcon.RETURN_TO_CHAT -> Icons.AutoMirrored.Rounded.KeyboardArrowLeft
    ThreadHeaderIcon.FILES -> Icons.Rounded.Folder
    ThreadHeaderIcon.TERMINAL -> Icons.Rounded.Terminal
    ThreadHeaderIcon.GIT -> Icons.Rounded.AccountTree
    ThreadHeaderIcon.MERGE_BACK -> Icons.AutoMirrored.Rounded.CallMerge
}

private fun ThreadActionsMenuItem.toGoatMenuAction(): GoatMenuAction = GoatMenuAction(
    id = id,
    title = title,
    onClick = onClick,
    icon = menuItemIcon(id, title),
    subtitle = subtitle,
    enabled = !disabled,
    selected = selected,
    destructive = destructive,
)

private fun menuItemIcon(id: String, title: String): ImageVector? = when {
    id == "board" -> Icons.Rounded.Dashboard
    id == "copy-thread" || title == "Copy thread" -> Icons.Rounded.ContentCopy
    id == "find-in-thread" || title == "Find in thread" -> Icons.Rounded.Search
    id.startsWith("project-script:") || title.startsWith("Run ") -> Icons.Rounded.PlayArrow
    id == "side-chat-open" || title == "Open side chat" -> Icons.AutoMirrored.Rounded.Chat
    id == "side-chat-back" || title == "Back to main thread" -> Icons.AutoMirrored.Rounded.ArrowBack
    id == "side-chat-archive" || title == "Archive side chat" -> Icons.Rounded.Archive
    id == "input-history" || title == "Computer use history" -> Icons.Rounded.History
    id == "bot-follow" || id == "bot-stop-following" ||
        title == "Ask a bot to follow…" || title == "Stop following" -> Icons.Rounded.SmartToy
    title == "Open files" || title == "Close files" -> Icons.Rounded.Folder
    title.startsWith("Open terminal") -> Icons.Rounded.Terminal
    title == "Open git controls" -> Icons.Rounded.AccountTree
    title == "Merge back to source" -> Icons.AutoMirrored.Rounded.CallMerge
    else -> null
}
