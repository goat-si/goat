package si.goat.mobile.ui.features.threads

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.spring
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.HelpOutline
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Archive
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.GppMaybe
import androidx.compose.material.icons.outlined.MoreHoriz
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.outlined.Unarchive
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.MenuDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import si.goat.mobile.core.InboxItemKind
import si.goat.mobile.core.PullRequestBadgeState
import si.goat.mobile.core.ThreadSummary
import si.goat.mobile.ui.components.GoatChip
import si.goat.mobile.ui.components.GoatMenu
import si.goat.mobile.ui.components.GoatMenuAction
import si.goat.mobile.ui.components.GoatProviderGlyph
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.theme.GoatLayout
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens
import si.goat.mobile.ui.theme.GoatType
import si.goat.mobile.ui.theme.hairline
import si.goat.mobile.ui.theme.icon
import si.goat.mobile.ui.theme.iconMuted
import si.goat.mobile.ui.workspace.HomeMachineFilterMenu
import si.goat.mobile.ui.workspace.HomeMachinePill
import kotlin.math.roundToInt

private val SwipeActionSlotWidth = 58.dp
private val SwipeActionCircleSize = 36.dp
private const val RECEDED_ROW_ALPHA = 0.55f

/**
 * Single horizontal filter chip bar matching RN `ThreadListFilters.tsx` and Screenshots 1, 2, 4:
 * `[● 💻 All machines · online/total ▾]` · `[>_ Terminals N]` · `[All projects ▾]`
 * plus the collapsible search field when Search is toggled open.
 */
@Composable
internal fun ThreadsFilterHeader(
    state: ThreadsUiState,
    onSearchChange: (String) -> Unit,
    onSelectMachine: (String?) -> Unit,
    onSelectProject: (String?) -> Unit,
    onToggleTerminals: () -> Unit,
    onResetFilters: () -> Unit,
    onOpenPairing: () -> Unit,
) {
    val colors = GoatTheme.colors
    var machineMenuOpen by remember { mutableStateOf(false) }
    var projectMenuOpen by remember { mutableStateOf(false) }
    val onlineCount = state.hosts.count { it.isOnline }
    val totalCount = state.hosts.size

    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (state.isSearchOpen) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 4.dp),
            ) {
                GoatSearchField(
                    query = state.searchQuery,
                    placeholder = "Search threads",
                    onQueryChange = onSearchChange,
                    autoFocus = true,
                )
            }
        }

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 2.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box {
                HomeMachinePill(
                    selectedMachineName = state.selectedMachine,
                    onlineCount = onlineCount,
                    totalCount = totalCount,
                    needsYouCount = state.needsYouCount,
                    active = state.selectedMachine != null,
                    onClick = {
                        if (state.hosts.isEmpty()) {
                            onOpenPairing()
                        } else {
                            machineMenuOpen = true
                        }
                    },
                )
                HomeMachineFilterMenu(
                    expanded = machineMenuOpen,
                    hosts = state.hosts,
                    selectedMachineName = state.selectedMachine,
                    onDismiss = { machineMenuOpen = false },
                    onSelectMachine = onSelectMachine,
                    onPairMachine = onOpenPairing,
                )
            }

            if (!state.isSearchOpen || state.terminalsFilterSelected) {
                GoatChip(
                    label = "Terminals ${state.activeTerminalCount}",
                    selected = state.terminalsFilterSelected,
                    glass = true,
                    leading = {
                        Icon(
                            imageVector = Icons.Outlined.Terminal,
                            contentDescription = null,
                            tint = if (state.terminalsFilterSelected) colors.onPrimary else colors.iconMuted,
                            modifier = Modifier.size(15.dp),
                        )
                    },
                    onClick = onToggleTerminals,
                )
            }

            if (!state.terminalsFilterSelected) {
                Box {
                    GoatChip(
                        label = state.selectedProjectDisplayLabel,
                        selected = state.selectedProject != null,
                        glass = true,
                        trailingIcon = Icons.Rounded.KeyboardArrowDown,
                        onClick = { projectMenuOpen = true },
                    )
                    ThreadsProjectFilterMenu(
                        expanded = projectMenuOpen,
                        projects = state.availableProjects,
                        selectedProject = state.selectedProject,
                        onDismiss = { projectMenuOpen = false },
                        onSelectProject = onSelectProject,
                    )
                }
            }

            if (state.statusFilter == ThreadStatusFilter.ARCHIVED) {
                GoatChip(
                    label = "Archived",
                    selected = true,
                    onClick = onResetFilters,
                )
            }

            if (state.hasActiveFilters) {
                Box(
                    modifier = Modifier
                        .size(GoatLayout.MinTouchTarget)
                        .clip(CircleShape)
                        .semantics { contentDescription = "Reset thread filters" }
                        .clickable(role = Role.Button, onClick = onResetFilters),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Cancel,
                        contentDescription = null,
                        tint = colors.iconMuted,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
        }
    }
}

/**
 * Anchored opaque project filter popover matching `Home--threads-project-filter-menu.png`:
 * `"Filter threads by project"` muted header, leading checkmark on selected row,
 * `"All projects"`, distinct projects, and `"No project"`.
 */
@Composable
internal fun ThreadsProjectFilterMenu(
    expanded: Boolean,
    projects: List<String>,
    selectedProject: String?,
    onDismiss: () -> Unit,
    onSelectProject: (String?) -> Unit,
) {
    val colors = GoatTheme.colors
    DropdownMenu(
        expanded = expanded,
        onDismissRequest = onDismiss,
        modifier = Modifier.widthIn(min = 232.dp),
        shape = RoundedCornerShape(20.dp),
        containerColor = colors.card,
        tonalElevation = 0.dp,
        shadowElevation = 10.dp,
        border = BorderStroke(GoatLayout.BorderWidth, colors.border),
    ) {
        Text(
            text = "Filter threads by project",
            style = GoatType.Caption,
            color = colors.foregroundMuted,
            modifier = Modifier
                .padding(horizontal = 18.dp, vertical = 10.dp)
                .semantics { heading() },
        )
        ProjectFilterMenuRow(
            label = "All projects",
            selected = selectedProject == null,
            onClick = {
                onDismiss()
                onSelectProject(null)
            },
        )
        projects.forEach { project ->
            ProjectFilterMenuRow(
                label = project,
                selected = selectedProject == project,
                onClick = {
                    onDismiss()
                    onSelectProject(project)
                },
            )
        }
        ProjectFilterMenuRow(
            label = "No project",
            selected = selectedProject == NO_PROJECT_FILTER_KEY,
            onClick = {
                onDismiss()
                onSelectProject(NO_PROJECT_FILTER_KEY)
            },
        )
    }
}

@Composable
private fun ProjectFilterMenuRow(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    DropdownMenuItem(
        text = {
            Text(
                text = label,
                style = GoatType.Body.copy(
                    fontWeight = if (selected) FontWeight.Medium else FontWeight.Normal,
                    fontSize = 16.sp,
                ),
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        },
        leadingIcon = {
            Box(
                modifier = Modifier.size(20.dp),
                contentAlignment = Alignment.Center,
            ) {
                if (selected) {
                    Icon(
                        imageVector = Icons.Rounded.Check,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
        },
        onClick = onClick,
        modifier = Modifier.semantics { this.selected = selected },
        colors = MenuDefaults.itemColors(textColor = colors.foreground),
    )
}

/**
 * `"Priority (N)"` section header with horizontal hairline rule and right `...` overflow menu
 * matching `Home--threads-paired-default.png` and RN `ThreadListV2PriorityHeader.tsx`.
 */
@Composable
internal fun ThreadPrioritySectionHeader(
    label: String,
    showProjectSections: Boolean,
    showingArchived: Boolean,
    onMarkAllRead: () -> Unit,
    onToggleProjectSections: () -> Unit,
    onToggleArchivedView: () -> Unit,
) {
    val colors = GoatTheme.colors
    var menuExpanded by remember { mutableStateOf(false) }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 16.dp, end = 6.dp, top = 4.dp, bottom = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(
            text = label,
            style = GoatType.Caption.copy(fontWeight = FontWeight.Medium),
            color = colors.foregroundMuted,
            modifier = Modifier.semantics { heading() },
        )
        HorizontalDivider(
            thickness = GoatLayout.HairlineWidth,
            color = colors.hairline,
            modifier = Modifier.weight(1f),
        )
        Box {
            Box(
                modifier = Modifier
                    .size(GoatLayout.MinTouchTarget)
                    .clip(CircleShape)
                    .semantics { contentDescription = "Priority actions" }
                    .clickable(role = Role.Button, onClick = { menuExpanded = true }),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Rounded.MoreHoriz,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
            }
            GoatMenu(
                expanded = menuExpanded,
                onDismissRequest = { menuExpanded = false },
                title = "Priority",
                items = listOf(
                    GoatMenuAction(
                        id = "mark-all-read",
                        title = "Mark all as read",
                        onClick = onMarkAllRead,
                    ),
                    GoatMenuAction(
                        id = "group-by-project",
                        title = if (showProjectSections) "Priority list" else "Group by project",
                        onClick = onToggleProjectSections,
                    ),
                    GoatMenuAction(
                        id = "toggle-archived",
                        title = if (showingArchived) "Show active threads" else "Show archived threads",
                        onClick = onToggleArchivedView,
                    ),
                ),
            )
        }
    }
}

@Composable
internal fun ThreadProjectHeader(
    projectName: String,
    count: Int,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = 8.dp, bottom = 4.dp, start = 16.dp, end = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Icon(
            imageVector = Icons.Outlined.Folder,
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(15.dp),
        )
        Text(
            text = projectName,
            style = MaterialTheme.typography.labelLarge,
            color = colors.foregroundMuted,
            modifier = Modifier.weight(1f),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            text = count.toString(),
            style = GoatTokens.TabularNumericStyle,
            color = colors.foregroundTertiary,
        )
    }
}

/**
 * Flat hairline-separated swipeable thread row matching RN `ThreadListV2Row` and Screenshots 1, 2, 3:
 * - Zero outer boxed card (`PHIL-01`); `20.dp` start-inset hairline divider between rows.
 * - Leading monochrome provider glyph + single-line title + right status (`Input`, `Approval`,
 *   `Working` + spinner, or quiet relative time) + subtitle row (`[folder] projectName`).
 * - Swipe-left reveals circular `Settle` (solid primary circle + checkmark) and `Snooze`
 *   (recessed circle + clock -> snooze presets), with single-open coordination.
 * - Long-press opens the anchored opaque context menu (`Copy thread`, `Fork thread`,
 *   `Copy thread ID`, `Settle`, `Snooze >`, `Pin`, `More >`).
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun ThreadRowCard(
    thread: ThreadSummary,
    pendingInboxKind: InboxItemKind? = null,
    isSwipeOpen: Boolean = false,
    showBottomDivider: Boolean = true,
    onSwipeDragStart: () -> Unit = {},
    onSwipeOpenChange: (Boolean) -> Unit = {},
    onClick: () -> Unit,
    onTogglePin: () -> Unit,
    onSetArchived: (Boolean) -> Unit,
    onSnooze: (ThreadSnoozePreset) -> Unit = {},
    onCopyThread: () -> Unit = {},
    onCopyThreadId: () -> Unit = {},
    onToggleOwnedOnly: () -> Unit = {},
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val haptics = LocalHapticFeedback.current
    val density = LocalDensity.current
    val scope = rememberCoroutineScope()

    var contextMenuExpanded by remember(thread.id) { mutableStateOf(false) }
    var swipeSnoozeMenuExpanded by remember(thread.id) { mutableStateOf(false) }

    val visualStatus = resolveThreadRowVisualStatus(thread, pendingInboxKind)
    val recede = shouldRecedeThreadRow(visualStatus)
    val providerKind = resolveThreadProviderKind(thread)
    val hasSnoozeAction = !thread.isArchived
    val actionsWidthDp = if (hasSnoozeAction) SwipeActionSlotWidth * 2 else SwipeActionSlotWidth
    val maxRevealPx = with(density) { actionsWidthDp.toPx() }
    val snapThresholdPx = maxRevealPx * 0.42f
    val offsetX = remember(thread.id) { Animatable(0f) }

    LaunchedEffect(isSwipeOpen, maxRevealPx) {
        val target = if (isSwipeOpen) -maxRevealPx else 0f
        if (offsetX.targetValue != target) {
            offsetX.animateTo(
                targetValue = target,
                animationSpec = spring(
                    dampingRatio = Spring.DampingRatioNoBouncy,
                    stiffness = Spring.StiffnessMedium,
                ),
            )
        }
    }

    val titleWeight = when {
        recede -> FontWeight.Normal
        thread.unreadCount > 0 || thread.needsAttention || visualStatus == ThreadRowVisualStatus.INPUT ||
            visualStatus == ThreadRowVisualStatus.APPROVAL -> FontWeight.SemiBold
        else -> FontWeight.Medium
    }
    val settleLabel = if (thread.isArchived) "Restore" else "Settle"

    val customA11yActions = buildList {
        add(
            CustomAccessibilityAction(settleLabel) {
                onSetArchived(!thread.isArchived)
                true
            },
        )
        if (hasSnoozeAction) {
            add(
                CustomAccessibilityAction("Snooze") {
                    swipeSnoozeMenuExpanded = true
                    true
                },
            )
        }
        add(
            CustomAccessibilityAction(if (thread.isPinned) "Unpin" else "Pin") {
                onTogglePin()
                true
            },
        )
        add(
            CustomAccessibilityAction("Thread options") {
                contextMenuExpanded = true
                true
            },
        )
    }

    val showSwipeTray = isSwipeOpen || offsetX.value < -0.5f

    Box(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.screen),
    ) {
        // Right-aligned swipe actions tray composed only while revealed so closed rows never leak
        // hidden clickable buttons into TalkBack semantics (Screenshot 2).
        if (showSwipeTray) {
            Row(
                modifier = Modifier
                    .align(Alignment.CenterEnd)
                    .width(actionsWidthDp)
                    .heightIn(min = 66.dp)
                    .padding(end = 6.dp),
                horizontalArrangement = Arrangement.SpaceEvenly,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                SwipeActionColumn(
                    label = settleLabel,
                    contentDescription = "$settleLabel ${thread.title}",
                    circleColor = colors.primary,
                    iconTint = colors.onPrimary,
                    icon = if (thread.isArchived) Icons.Outlined.Unarchive else Icons.Rounded.Check,
                    onClick = {
                        onSwipeOpenChange(false)
                        onSetArchived(!thread.isArchived)
                    },
                )
                if (hasSnoozeAction) {
                    SwipeActionColumn(
                        label = "Snooze",
                        contentDescription = "Snooze ${thread.title}",
                        circleColor = colors.groupedCard,
                        iconTint = colors.foreground,
                        icon = Icons.Outlined.Schedule,
                        onClick = { swipeSnoozeMenuExpanded = true },
                    )
                }
            }
        }

        // Keep the Snooze preset menu anchored outside the swipe-tray guard so TalkBack's
        // CustomAccessibilityAction("Snooze") can open it even while the row is closed.
        if (hasSnoozeAction) {
            Box(modifier = Modifier.align(Alignment.CenterEnd)) {
                ThreadSnoozePresetMenu(
                    expanded = swipeSnoozeMenuExpanded,
                    onDismiss = { swipeSnoozeMenuExpanded = false },
                    onSelectPreset = { preset ->
                        swipeSnoozeMenuExpanded = false
                        onSwipeOpenChange(false)
                        onSnooze(preset)
                    },
                )
            }
        }

        // Foreground row content
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .offset { IntOffset(offsetX.value.roundToInt(), 0) }
                .background(colors.screen)
                .pointerInput(thread.id, maxRevealPx) {
                    detectHorizontalDragGestures(
                        onDragStart = { onSwipeDragStart() },
                        onDragEnd = {
                            scope.launch {
                                val shouldOpen = -offsetX.value >= snapThresholdPx
                                onSwipeOpenChange(shouldOpen)
                                offsetX.animateTo(
                                    targetValue = if (shouldOpen) -maxRevealPx else 0f,
                                    animationSpec = spring(
                                        dampingRatio = Spring.DampingRatioNoBouncy,
                                        stiffness = Spring.StiffnessMedium,
                                    ),
                                )
                            }
                        },
                        onDragCancel = {
                            scope.launch {
                                val shouldOpen = -offsetX.value >= snapThresholdPx
                                onSwipeOpenChange(shouldOpen)
                                offsetX.animateTo(if (shouldOpen) -maxRevealPx else 0f)
                            }
                        },
                        onHorizontalDrag = { change, dragAmount ->
                            val next = (offsetX.value + dragAmount).coerceIn(-maxRevealPx, 0f)
                            if (offsetX.value < 0f || dragAmount < 0f) {
                                change.consume()
                                scope.launch { offsetX.snapTo(next) }
                            }
                        },
                    )
                }
                .semantics { customActions = customA11yActions }
                .combinedClickable(
                    role = Role.Button,
                    onClickLabel = "Open ${thread.title}",
                    onLongClickLabel = "Thread options",
                    onClick = {
                        if (isSwipeOpen) {
                            onSwipeOpenChange(false)
                        } else {
                            onClick()
                        }
                    },
                    onLongClick = {
                        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                        onSwipeOpenChange(false)
                        contextMenuExpanded = true
                    },
                ),
        ) {
            Column(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .alpha(if (recede) RECEDED_ROW_ALPHA else 1f)
                        .padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    // Line 1: Provider icon + Title + Right status / relative time
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        GoatProviderGlyph(
                            kind = providerKind,
                            size = 15.dp,
                            tint = colors.foregroundMuted,
                        )
                        Text(
                            text = thread.title,
                            style = GoatType.RowTitle.copy(fontWeight = titleWeight),
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        ThreadRowTrailingStatus(
                            thread = thread,
                            visualStatus = visualStatus,
                        )
                    }

                    // Line 2: Folder icon + Project name (+ optional monochrome PR badge)
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Folder,
                            contentDescription = null,
                            tint = colors.foregroundTertiary,
                            modifier = Modifier.size(14.dp),
                        )
                        Text(
                            text = thread.projectName.ifBlank { "No project" },
                            style = GoatType.Caption,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )

                        val prState = thread.pullRequestState
                        val prNumber = thread.pullRequestNumber
                        if (prState != null && prNumber != null) {
                            PullRequestStateBadge(state = prState, number = prNumber)
                        }
                    }
                }

                if (showBottomDivider) {
                    HorizontalDivider(
                        thickness = GoatLayout.HairlineWidth,
                        color = colors.hairline,
                        modifier = Modifier.padding(start = 20.dp),
                    )
                }
            }

            // Long-press anchored context menu (Screenshot 3)
            ThreadRowContextMenu(
                expanded = contextMenuExpanded,
                thread = thread,
                onDismiss = { contextMenuExpanded = false },
                onCopyThread = onCopyThread,
                onCopyThreadId = onCopyThreadId,
                onSettleOrRestore = { onSetArchived(!thread.isArchived) },
                onSnooze = onSnooze,
                onTogglePin = onTogglePin,
                onArchiveToggle = { onSetArchived(!thread.isArchived) },
                onToggleOwnedOnly = onToggleOwnedOnly,
            )
        }
    }
}

@Composable
private fun ThreadRowTrailingStatus(
    thread: ThreadSummary,
    visualStatus: ThreadRowVisualStatus,
) {
    val colors = GoatTheme.colors
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        if (thread.isPinned) {
            Icon(
                imageVector = Icons.Outlined.PushPin,
                contentDescription = "Pinned",
                tint = colors.foregroundTertiary,
                modifier = Modifier.size(12.dp),
            )
        }
        when (visualStatus) {
            ThreadRowVisualStatus.INPUT -> {
                Text(
                    text = "Input",
                    style = GoatType.Badge.copy(fontWeight = FontWeight.Bold),
                    color = colors.focus,
                    maxLines = 1,
                )
                Icon(
                    imageVector = Icons.AutoMirrored.Outlined.HelpOutline,
                    contentDescription = null,
                    tint = colors.focus,
                    modifier = Modifier.size(14.dp),
                )
            }
            ThreadRowVisualStatus.APPROVAL -> {
                Text(
                    text = "Approval",
                    style = GoatType.Badge.copy(fontWeight = FontWeight.Bold),
                    color = colors.warning,
                    maxLines = 1,
                )
                Icon(
                    imageVector = Icons.Outlined.GppMaybe,
                    contentDescription = null,
                    tint = colors.warning,
                    modifier = Modifier.size(14.dp),
                )
            }
            ThreadRowVisualStatus.WORKING -> {
                Text(
                    text = "Working",
                    style = GoatType.Badge.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foregroundMuted,
                    maxLines = 1,
                )
                CircularProgressIndicator(
                    color = colors.foregroundMuted,
                    strokeWidth = 1.5.dp,
                    modifier = Modifier.size(13.dp),
                )
            }
            ThreadRowVisualStatus.IDLE -> {
                if (thread.updatedRelativeLabel.isNotBlank()) {
                    Text(
                        text = thread.updatedRelativeLabel,
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundTertiary,
                        maxLines = 1,
                    )
                }
            }
        }
    }
}

@Composable
private fun SwipeActionColumn(
    label: String,
    contentDescription: String,
    circleColor: androidx.compose.ui.graphics.Color,
    iconTint: androidx.compose.ui.graphics.Color,
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .width(SwipeActionSlotWidth)
            .heightIn(min = GoatLayout.MinTouchTarget)
            .semantics(mergeDescendants = true) { this.contentDescription = contentDescription }
            .clickable(role = Role.Button, onClick = onClick)
            .padding(vertical = 4.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterVertically),
    ) {
        Box(
            modifier = Modifier
                .size(SwipeActionCircleSize)
                .clip(CircleShape)
                .background(circleColor),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = iconTint,
                modifier = Modifier.size(16.dp),
            )
        }
        Text(
            text = label,
            style = GoatType.DockLabel,
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

private enum class ThreadContextSubmenu {
    ROOT,
    SNOOZE,
    MORE,
}

/**
 * Anchored opaque long-press context menu matching `Home--thread-row-long-press-menu.png`:
 * `Copy thread`, `Fork thread` (disabled with subtitle), `Copy thread ID`, `Settle`,
 * `Snooze >`, `Pin`, `More >`.
 */
@Composable
internal fun ThreadRowContextMenu(
    expanded: Boolean,
    thread: ThreadSummary,
    onDismiss: () -> Unit,
    onCopyThread: () -> Unit,
    onCopyThreadId: () -> Unit,
    onSettleOrRestore: () -> Unit,
    onSnooze: (ThreadSnoozePreset) -> Unit,
    onTogglePin: () -> Unit,
    onArchiveToggle: () -> Unit,
    onToggleOwnedOnly: () -> Unit,
) {
    val colors = GoatTheme.colors
    var submenu by remember(expanded, thread.id) { mutableStateOf(ThreadContextSubmenu.ROOT) }
    val items = remember(thread.id, thread.isArchived, thread.isPinned) {
        buildThreadRowContextMenuItems(thread = thread, canFork = false)
    }

    DropdownMenu(
        expanded = expanded,
        onDismissRequest = onDismiss,
        modifier = Modifier.widthIn(min = 248.dp, max = 288.dp),
        shape = RoundedCornerShape(20.dp),
        containerColor = colors.card,
        tonalElevation = 0.dp,
        shadowElevation = 12.dp,
        border = BorderStroke(GoatLayout.BorderWidth, colors.border),
    ) {
        when (submenu) {
            ThreadContextSubmenu.ROOT -> {
                items.forEach { item ->
                    val leadingIcon = when (item.id) {
                        ThreadRowContextMenuItemId.COPY_THREAD -> Icons.Outlined.ContentCopy
                        ThreadRowContextMenuItemId.FORK_THREAD -> Icons.AutoMirrored.Rounded.CallSplit
                        ThreadRowContextMenuItemId.COPY_THREAD_ID -> Icons.Outlined.ContentCopy
                        ThreadRowContextMenuItemId.SETTLE_OR_RESTORE ->
                            if (thread.isArchived) Icons.Outlined.Unarchive else Icons.Rounded.Check
                        ThreadRowContextMenuItemId.SNOOZE -> Icons.Outlined.Schedule
                        ThreadRowContextMenuItemId.PIN_OR_UNPIN -> Icons.Outlined.PushPin
                        ThreadRowContextMenuItemId.MORE -> Icons.Outlined.MoreHoriz
                    }
                    DropdownMenuItem(
                        text = {
                            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(
                                    text = item.title,
                                    style = GoatType.Body.copy(fontSize = 16.sp),
                                    color = if (item.enabled) colors.foreground else colors.iconMuted,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                if (item.subtitle != null) {
                                    Text(
                                        text = item.subtitle,
                                        style = GoatType.Caption,
                                        color = colors.foregroundMuted,
                                        maxLines = 2,
                                    )
                                }
                            }
                        },
                        leadingIcon = {
                            Icon(
                                imageVector = leadingIcon,
                                contentDescription = null,
                                tint = if (item.enabled) colors.icon else colors.iconMuted,
                                modifier = Modifier.size(20.dp),
                            )
                        },
                        trailingIcon = if (item.hasSubmenu) {
                            {
                                Icon(
                                    imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                                    contentDescription = null,
                                    tint = colors.iconMuted,
                                    modifier = Modifier.size(18.dp),
                                )
                            }
                        } else {
                            null
                        },
                        enabled = item.enabled,
                        onClick = {
                            when (item.id) {
                                ThreadRowContextMenuItemId.COPY_THREAD -> {
                                    onDismiss()
                                    onCopyThread()
                                }
                                ThreadRowContextMenuItemId.FORK_THREAD -> Unit
                                ThreadRowContextMenuItemId.COPY_THREAD_ID -> {
                                    onDismiss()
                                    onCopyThreadId()
                                }
                                ThreadRowContextMenuItemId.SETTLE_OR_RESTORE -> {
                                    onDismiss()
                                    onSettleOrRestore()
                                }
                                ThreadRowContextMenuItemId.SNOOZE -> {
                                    submenu = ThreadContextSubmenu.SNOOZE
                                }
                                ThreadRowContextMenuItemId.PIN_OR_UNPIN -> {
                                    onDismiss()
                                    onTogglePin()
                                }
                                ThreadRowContextMenuItemId.MORE -> {
                                    submenu = ThreadContextSubmenu.MORE
                                }
                            }
                        },
                        colors = MenuDefaults.itemColors(
                            textColor = colors.foreground,
                            disabledTextColor = colors.iconMuted,
                        ),
                    )
                }
            }

            ThreadContextSubmenu.SNOOZE -> {
                DropdownMenuItem(
                    text = { Text("Snooze", style = GoatType.SectionTitle, color = colors.foreground) },
                    leadingIcon = {
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                            contentDescription = "Back",
                            tint = colors.icon,
                            modifier = Modifier.size(18.dp),
                        )
                    },
                    onClick = { submenu = ThreadContextSubmenu.ROOT },
                )
                HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.hairline)
                ThreadSnoozePreset.entries.forEach { preset ->
                    DropdownMenuItem(
                        text = {
                            Column {
                                Text(preset.label, style = GoatType.Body, color = colors.foreground)
                                Text(preset.subtitle, style = GoatType.Caption, color = colors.foregroundMuted)
                            }
                        },
                        onClick = {
                            onDismiss()
                            onSnooze(preset)
                        },
                    )
                }
            }

            ThreadContextSubmenu.MORE -> {
                DropdownMenuItem(
                    text = { Text("More", style = GoatType.SectionTitle, color = colors.foreground) },
                    leadingIcon = {
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                            contentDescription = "Back",
                            tint = colors.icon,
                            modifier = Modifier.size(18.dp),
                        )
                    },
                    onClick = { submenu = ThreadContextSubmenu.ROOT },
                )
                HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.hairline)
                DropdownMenuItem(
                    text = {
                        Text(
                            text = if (thread.isArchived) "Unarchive thread" else "Archive thread",
                            style = GoatType.Body,
                            color = colors.foreground,
                        )
                    },
                    leadingIcon = {
                        Icon(
                            imageVector = if (thread.isArchived) Icons.Outlined.Unarchive else Icons.Outlined.Archive,
                            contentDescription = null,
                            tint = colors.icon,
                            modifier = Modifier.size(19.dp),
                        )
                    },
                    onClick = {
                        onDismiss()
                        onArchiveToggle()
                    },
                )
                DropdownMenuItem(
                    text = {
                        Text(
                            text = "Toggle owned agents only",
                            style = GoatType.Body,
                            color = colors.foreground,
                        )
                    },
                    onClick = {
                        onDismiss()
                        onToggleOwnedOnly()
                    },
                )
            }
        }
    }
}

@Composable
private fun ThreadSnoozePresetMenu(
    expanded: Boolean,
    onDismiss: () -> Unit,
    onSelectPreset: (ThreadSnoozePreset) -> Unit,
) {
    val colors = GoatTheme.colors
    DropdownMenu(
        expanded = expanded,
        onDismissRequest = onDismiss,
        modifier = Modifier.widthIn(min = 220.dp),
        shape = RoundedCornerShape(20.dp),
        containerColor = colors.card,
        tonalElevation = 0.dp,
        shadowElevation = 10.dp,
        border = BorderStroke(GoatLayout.BorderWidth, colors.border),
    ) {
        Text(
            text = "Snooze until",
            style = GoatType.Caption,
            color = colors.foregroundMuted,
            modifier = Modifier
                .padding(horizontal = 16.dp, vertical = 8.dp)
                .semantics { heading() },
        )
        ThreadSnoozePreset.entries.forEach { preset ->
            DropdownMenuItem(
                text = {
                    Column {
                        Text(preset.label, style = GoatType.Body, color = colors.foreground)
                        Text(preset.subtitle, style = GoatType.Caption, color = colors.foregroundMuted)
                    }
                },
                onClick = { onSelectPreset(preset) },
            )
        }
    }
}

@Composable
internal fun LoadMoreThreadsButton(
    isLoading: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 12.dp),
    ) {
        Button(
            onClick = onClick,
            enabled = !isLoading,
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            colors = ButtonDefaults.buttonColors(
                containerColor = colors.secondarySurface,
                contentColor = colors.onSecondarySurface,
            ),
            elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.MinTouchTarget),
        ) {
            Text(
                text = if (isLoading) "Loading more threads..." else "Load older threads",
                color = colors.onSecondarySurface,
            )
        }
    }
}

/**
 * Monochrome PR reference pill on default thread list rows (`PHIL-03` Tactile Monochrome:
 * chromatic PR badges stay on dedicated Pull Requests surfaces, not resting thread list rows).
 */
@Composable
private fun PullRequestStateBadge(
    state: PullRequestBadgeState,
    number: Int,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = colors.groupedCard,
        modifier = Modifier.semantics {
            contentDescription = "Pull request #$number, ${state.name.lowercase()}"
        },
    ) {
        Text(
            text = "#$number",
            style = GoatTokens.TabularNumericStyle,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
        )
    }
}
