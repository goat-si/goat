package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.CallMerge
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.automirrored.rounded.Chat
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
import androidx.compose.material.icons.automirrored.rounded.ManageSearch
import androidx.compose.material.icons.automirrored.rounded.Undo
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.rounded.AccountTree
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Archive
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.Dashboard
import androidx.compose.material.icons.rounded.DeleteOutline
import androidx.compose.material.icons.rounded.FastForward
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Language
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.PauseCircleOutline
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.PlayCircleOutline
import androidx.compose.material.icons.rounded.Restore
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.SmartToy
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.GoatHeaderTitle
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.components.goatFloatingSurface
import si.goat.mobile.features.adaptive.AdaptiveDetailLeadingButton
import si.goat.mobile.features.adaptive.AdaptiveDetailLeadingKind
import si.goat.mobile.features.adaptive.rememberAdaptiveDetailLeadingKind
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.icon
import si.goat.mobile.designsystem.theme.iconMuted

// Space between a 48dp touch slot edge and the 38dp floating circle inside it (matches GoatHeader.kt).
private val HeaderSlotInset = (GoatLayout.MinTouchTarget - GoatLayout.HeaderActionButtonSize) / 2
private val HeaderPillSlotWidth = 40.dp
private const val STACKED_TITLE_MAX_FONT_SCALE = 1.2f
private val HeaderPillIconSize = 19.dp

/**
 * Thread detail header shaped after the native iOS/RN thread header:
 * - Floating circular back button ([GoatHeaderCircleButton]).
 * - Two-line title ([GoatHeaderTitle]) and muted caption subtitle. With large text it collapses to one row while the
 *   composer IME is active (`compact = true`).
 * - Unified floating trailing pill in RN order `[actions (...), terminal, folder, branch]` when
 *   available, overflowing excess actions into the anchored "Thread actions" menu on narrow widths.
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
    autoReviewActive: Boolean = false,
    isSideChat: Boolean = false,
    windowInsets: WindowInsets = WindowInsets.statusBars,
) {
    val colors = GoatTheme.colors
    val fontScale = LocalDensity.current.fontScale
    val hasLeading = rememberAdaptiveDetailLeadingKind(
        allowSidebarToggle = !isSideChat,
        hasBack = onNavigateBack != null,
    ) != AdaptiveDetailLeadingKind.NONE
    val hasMenu = menuItems.isNotEmpty()

    BoxWithConstraints(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.screen)
            .windowInsetsPadding(windowInsets),
    ) {
        val headerWidthDp = maxWidth.value
        val split = splitThreadHeaderPillActions(
            actions = directActions,
            widthDp = headerWidthDp,
            hasLeading = hasLeading,
            hasMenu = hasMenu,
            fontScale = fontScale,
            pillSlotWidthDp = HeaderPillSlotWidth.value.toInt(),
        )
        val mergedOverflow = mergeAndroidHeaderOverflowMenu(
            overflowActions = split.overflowActions,
            menuTitle = stringResource(R.string.w11f_mount_thread_actions),
            menuItems = menuItems,
            moreLabel = stringResource(R.string.b34_more_actions),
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
            AdaptiveDetailLeadingButton(
                onBack = onNavigateBack,
                allowSidebarToggle = !isSideChat,
                backIcon = if (isSideChat) Icons.Rounded.KeyboardArrowDown else Icons.AutoMirrored.Rounded.ArrowBack,
                backContentDescription = stringResource(if (isSideChat) R.string.b34_back_to_main else R.string.action_back),
            )

            ThreadHeaderTitleBlock(
                title = title,
                subtitle = subtitle,
                // Title and project fit above each other in the same bar. Side by side they cut each other short, so that is for large text only.
                compact = compact && fontScale > STACKED_TITLE_MAX_FONT_SCALE,
                autoReviewActive = autoReviewActive,
                modifier = Modifier
                    .weight(1f)
                    .padding(
                        start = if (hasLeading) 4.dp else HeaderSlotInset,
                        end = 4.dp,
                    ),
            )

            if (mergedOverflow != null || split.visibleActions.isNotEmpty()) {
                ThreadHeaderUnifiedPill(
                    overflowMenu = mergedOverflow,
                    visibleActions = split.visibleActions,
                    showLabeledSideChatFinish = ThreadSideChatHeaderBudget.showsLabeledFinish(headerWidthDp, fontScale),
                )
            }
        }
    }
}

/** Unified trailing floating capsule in RN order: `[actions (...), terminal, folder, branch]`. */
@Composable
private fun ThreadHeaderUnifiedPill(
    overflowMenu: MergedAndroidOverflowMenu?,
    visibleActions: List<ThreadHeaderAction>,
    showLabeledSideChatFinish: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var menuExpanded by remember { mutableStateOf(false) }

    Box(
        modifier = modifier
            .padding(end = HeaderSlotInset)
            .height(GoatLayout.MinTouchTarget),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .matchParentSize()
                .padding(vertical = HeaderSlotInset)
                .goatFloatingSurface(
                    colors = colors,
                    shape = CircleShape,
                    shadowRadius = si.goat.mobile.designsystem.components.HeaderCircleShadowRadius,
                    shadowOffsetY = si.goat.mobile.designsystem.components.HeaderCircleShadowOffsetY,
                ),
        )
        val isSideChatFinishPill = visibleActions.any { it.icon == ThreadHeaderIcon.FINISH_SIDE_CHAT }
        Row(
            modifier = Modifier.padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (!isSideChatFinishPill && overflowMenu != null) {
                Box(contentAlignment = Alignment.Center) {
                    Box(
                        modifier = Modifier
                            .sizeIn(minWidth = HeaderPillSlotWidth, minHeight = GoatLayout.MinTouchTarget)
                            .clip(CircleShape)
                            .semantics(mergeDescendants = true) {
                                contentDescription = overflowMenu.accessibilityLabel
                            }
                            .clickable(role = Role.Button, onClick = { menuExpanded = true }),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.MoreHoriz,
                            contentDescription = null,
                            tint = colors.icon,
                            modifier = Modifier.size(HeaderPillIconSize),
                        )
                    }
                    GoatMenu(
                        expanded = menuExpanded,
                        onDismissRequest = { menuExpanded = false },
                        items = overflowMenu.items.map { it.toGoatMenuAction() },
                        title = overflowMenu.title,
                    )
                }
            }
            for (action in visibleActions) {
                val enabled = !action.disabled && !action.loading
                if (action.icon == ThreadHeaderIcon.FINISH_SIDE_CHAT) {
                    SideChatFinishHeaderAction(
                        showLabel = showLabeledSideChatFinish,
                        enabled = enabled,
                        onClick = action.onClick,
                    )
                    continue
                }
                val tint = when {
                    action.destructive -> colors.danger
                    action.selected -> colors.focus
                    !enabled -> colors.iconMuted
                    else -> colors.icon
                }
                Box(
                    modifier = Modifier
                        .sizeIn(minWidth = HeaderPillSlotWidth, minHeight = GoatLayout.MinTouchTarget)
                        .clip(CircleShape)
                        .semantics(mergeDescendants = true) {
                            contentDescription = action.accessibilityLabel
                            if (action.selected) selected = true
                        }
                        .clickable(enabled = enabled, role = Role.Button, onClick = action.onClick),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = action.icon.toImageVector(),
                        contentDescription = null,
                        tint = tint,
                        modifier = Modifier
                            .size(HeaderPillIconSize)
                            .alpha(if (enabled) 1f else 0.55f),
                    )
                }
            }
            if (isSideChatFinishPill && overflowMenu != null) {
                Box(contentAlignment = Alignment.Center) {
                    Box(
                        modifier = Modifier
                            .sizeIn(minWidth = HeaderPillSlotWidth, minHeight = GoatLayout.MinTouchTarget)
                            .clip(CircleShape)
                            .semantics(mergeDescendants = true) {
                                contentDescription = overflowMenu.accessibilityLabel
                            }
                            .clickable(role = Role.Button, onClick = { menuExpanded = true }),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.MoreHoriz,
                            contentDescription = null,
                            tint = colors.icon,
                            modifier = Modifier.size(HeaderPillIconSize),
                        )
                    }
                    GoatMenu(
                        expanded = menuExpanded,
                        onDismissRequest = { menuExpanded = false },
                        items = overflowMenu.items.map { it.toGoatMenuAction() },
                        title = overflowMenu.title,
                    )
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
    autoReviewActive: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val cleanSubtitle = subtitle?.takeIf { it.isNotBlank() }
    when {
        cleanSubtitle == null && !autoReviewActive -> GoatHeaderTitle(text = title, modifier = modifier)
        cleanSubtitle == null -> Row(
            modifier = modifier,
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            GoatHeaderTitle(text = title, modifier = Modifier.weight(1f, fill = false))
            ThreadAutoReviewBadge(active = true, colors = colors)
        }
        compact -> Row(
            modifier = modifier,
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            GoatHeaderTitle(
                text = title,
                modifier = Modifier.weight(1f, fill = false),
            )
            if (autoReviewActive) {
                ThreadAutoReviewBadge(active = true, colors = colors)
            }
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
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                GoatHeaderTitle(text = title, modifier = Modifier.weight(1f, fill = false))
                if (autoReviewActive) {
                    ThreadAutoReviewBadge(active = true, colors = colors)
                }
            }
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
    ThreadHeaderIcon.FINISH_SIDE_CHAT -> Icons.Rounded.Check
    ThreadHeaderIcon.FILES -> Icons.Outlined.Folder
    ThreadHeaderIcon.TERMINAL -> Icons.Outlined.Terminal
    ThreadHeaderIcon.GIT -> Icons.AutoMirrored.Rounded.CallSplit
    ThreadHeaderIcon.MERGE_BACK -> Icons.AutoMirrored.Rounded.CallMerge
}

private fun ThreadActionsMenuItem.toGoatMenuAction(): GoatMenuAction = GoatMenuAction(
    id = id,
    title = title,
    onClick = onClick,
    icon = icon?.toMenuVector() ?: menuItemIcon(id, title),
    subtitle = subtitle,
    enabled = !disabled,
    selected = selected,
    destructive = destructive,
)

internal fun menuItemIconForTest(id: String, title: String): ImageVector? = menuItemIcon(id, title)

private fun menuItemIcon(id: String, title: String): ImageVector? = when {
    id == "board" -> Icons.Rounded.Dashboard
    id == "copy-thread" || title == "Copy thread" -> Icons.Rounded.ContentCopy
    id == "find-in-thread" || title == "Find in thread" -> Icons.Rounded.Search
    id == "search-history" || title == "Search history" -> Icons.AutoMirrored.Rounded.ManageSearch
    id.startsWith("project-script:") || title.startsWith("Run ") -> Icons.Rounded.PlayArrow
    id == "side-chat-open" || title == "Open side chat" -> Icons.AutoMirrored.Rounded.Chat
    id == "side-chat-new" -> Icons.Rounded.Add
    id == "side-chat-back" || title == "Back to main thread" -> Icons.AutoMirrored.Rounded.ArrowBack
    id == "open-parent" -> Icons.AutoMirrored.Rounded.ArrowBack
    id == "side-chat-archive" || title == "Archive side chat" -> Icons.Rounded.Archive
    id == "side-chat-delete" || title == "Delete side chat" -> Icons.Rounded.DeleteOutline
    id == "input-history" || title == "Computer use history" -> Icons.Rounded.History
    id == "bot-follow" || id == "bot-stop-following" ||
        title == "Ask a bot to follow…" || title == "Stop following" -> Icons.Rounded.SmartToy
    id == "restore-workspace" || title == "Restore workspace" -> Icons.Rounded.Restore
    id == "goal-pause" || title == "Pause goal" -> Icons.Rounded.PauseCircleOutline
    id == "goal-resume" || title == "Resume goal" -> Icons.Rounded.PlayCircleOutline
    id == "goal-clear" || title == "Clear goal" -> Icons.Rounded.DeleteOutline
    id == "resume-queue" || title == "Resume queue" -> Icons.Rounded.FastForward
    id == "revert-checkpoint" || title == "Revert last checkpoint" -> Icons.AutoMirrored.Rounded.Undo
    id == OPEN_BROWSER_ITEM_ID -> Icons.Rounded.Language
    else -> null
}

private fun ThreadHeaderIcon.toMenuVector(): ImageVector = when (this) {
    ThreadHeaderIcon.RETURN_TO_CHAT -> Icons.AutoMirrored.Rounded.KeyboardArrowLeft
    ThreadHeaderIcon.FINISH_SIDE_CHAT -> Icons.Rounded.Check
    ThreadHeaderIcon.FILES -> Icons.Rounded.Folder
    ThreadHeaderIcon.TERMINAL -> Icons.Rounded.Terminal
    ThreadHeaderIcon.GIT -> Icons.Rounded.AccountTree
    ThreadHeaderIcon.MERGE_BACK -> Icons.AutoMirrored.Rounded.CallMerge
}
