package si.goat.mobile.features.threads.list

import androidx.compose.ui.draw.alpha
import si.goat.mobile.features.threads.ThreadListStatus
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.NotificationsActive
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material.icons.automirrored.outlined.ScheduleSend
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatConfirmDialog
import si.goat.mobile.designsystem.components.GoatSwipeActionRow
import si.goat.mobile.designsystem.components.GoatSwipeActionSpec
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.features.adaptive.LocalAdaptiveDetailState
import si.goat.mobile.navigation.LocalThreadBesideList

private const val ROW_NESTING_INDENT_DP = 16
private val NoOpOpenPullRequest: (GoatRoute) -> Unit = {}

/**
 * O(1) menu-availability predicate matching [ThreadRowActionResolver.resolveMenu] without
 * allocating full menu/submenu entry lists for every resting row during scroll.
 */
internal fun canOpenThreadRowMenu(
    context: ThreadRowActionContext,
    swipeModel: ThreadRowSwipeModel,
): Boolean = context.isRemote || context.canOperate || (!swipeModel.isEmpty && context.triageOnly)

/**
 * Flat full-width Android thread row matching RN `thread-list-v2-row-appearance.android.ts:5-6`,
 * `thread-list-v2-items.tsx:1045-1365`, and `thread-list-v2-row-meta.tsx:23-126`.
 *
 * Replaces the legacy bordered card, status dot, overflow button, two-line preview, monochrome
 * number badge, and unread count pill.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun ThreadListV2Row(
    entry: ThreadListV2Entry.ThreadRow,
    onOpenThread: () -> Unit,
    onOpenPullRequest: (GoatRoute) -> Unit,
    onDismissWoke: (() -> Unit)?,
    modifier: Modifier = Modifier,
    swipeModel: ThreadRowSwipeModel = ThreadRowSwipeModel(),
    menuEntries: List<ThreadRowMenuEntry> = emptyList(),
    canOpenMenu: Boolean = menuEntries.isNotEmpty(),
    resolveMenuEntries: (() -> List<ThreadRowMenuEntry>)? = null,
    swipeRevealed: Boolean = false,
    onSwipeRevealedChange: (Boolean) -> Unit = {},
    menuExpanded: Boolean = false,
    onMenuExpandedChange: (Boolean) -> Unit = {},
    onRowAction: (ThreadRowAction) -> Unit = {},
    liveTickNowMs: Long? = null,
) {
    val tr = appCopy()
    var snoozeMenuOpen by remember(entry.key) { mutableStateOf(false) }
    // A full swipe that would stop a running thread waits for this answer (ThreadRowActionResolver.fullSwipeNeedsConfirmation).
    var confirmingFullSwipe by remember(entry.key) { mutableStateOf<ThreadRowSwipeAction?>(null) }
    confirmingFullSwipe?.let { pending ->
        GoatConfirmDialog(
            title = stringResource(R.string.hb_swipe_stop_title),
            message = stringResource(R.string.hb_swipe_stop_message),
            confirmLabel = stringResource(R.string.hb_swipe_stop),
            dismissLabel = stringResource(R.string.action_cancel),
            onConfirm = {
                confirmingFullSwipe = null
                if (swipeModel.primary?.action == pending.action) onRowAction(pending.action)
            },
            onDismiss = { confirmingFullSwipe = null },
        )
    }

    val stopLabel = stringResource(R.string.b29_stop_thread, entry.thread.title)
    val primarySpec = remember(swipeModel.primary, onRowAction) {
        swipeModel.primary?.let { primary ->
            GoatSwipeActionSpec(
                label = tr(primary.label),
                icon = primary.icon.toImageVector(),
                accessibilityLabel = if (primary.action == ThreadRowAction.Stop) stopLabel else tr(primary.accessibilityLabel),
                destructive = primary.destructive,
                isPrimary = true,
                onClick = { onRowAction(primary.action) },
            )
        }
    }
    val secondarySpec = remember(swipeModel.snoozeMenuEntries != null, entry.thread.title) {
        if (swipeModel.snoozeMenuEntries != null) {
            GoatSwipeActionSpec(
                label = tr("Snooze"),
                icon = Icons.Outlined.Schedule,
                accessibilityLabel = tr("Choose when to snooze ${entry.thread.title}"),
                destructive = false,
                isPrimary = false,
                onClick = { snoozeMenuOpen = true },
            )
        } else {
            null
        }
    }

    val openOrCloseSwipe = remember(swipeRevealed, onSwipeRevealedChange, onOpenThread) {
        {
            if (swipeRevealed) onSwipeRevealedChange(false) else onOpenThread()
        }
    }
    val openContextMenu: (() -> Unit)? = remember(
        canOpenMenu,
        swipeRevealed,
        onSwipeRevealedChange,
        onMenuExpandedChange,
    ) {
        if (canOpenMenu) {
            {
                if (swipeRevealed) onSwipeRevealedChange(false)
                onMenuExpandedChange(true)
            }
        } else {
            null
        }
    }
    val onRevealedChange = remember(onSwipeRevealedChange) {
        { open: Boolean ->
            if (!open) snoozeMenuOpen = false
            onSwipeRevealedChange(open)
        }
    }
    val onFullSwipeCommit = remember(swipeModel.primary, onRowAction) {
        {
            swipeModel.primary?.let { primary ->
                if (ThreadRowActionResolver.fullSwipeNeedsConfirmation(primary)) confirmingFullSwipe = primary else onRowAction(primary.action)
            }
            Unit
        }
    }
    val onDismissMenu = remember(onMenuExpandedChange) {
        { onMenuExpandedChange(false) }
    }
    val snoozeEntries = swipeModel.snoozeMenuEntries
    val secondaryOverlay: (@Composable () -> Unit)? = remember(
        snoozeEntries,
        onSwipeRevealedChange,
        onRowAction,
    ) {
        snoozeEntries?.let { entries ->
            {
                if (snoozeMenuOpen) {
                    ThreadSnoozeDropdownMenu(
                        expanded = true,
                        entries = entries,
                        onDismiss = { snoozeMenuOpen = false },
                        onAction = { action ->
                            snoozeMenuOpen = false
                            onSwipeRevealedChange(false)
                            onRowAction(action)
                        },
                    )
                }
            }
        }
    }

    GoatSwipeActionRow(
        enabled = !swipeModel.isEmpty,
        primaryAction = primarySpec,
        secondaryAction = secondarySpec,
        compact = entry.variant == ThreadListV2RowVariant.SLIM,
        revealed = swipeRevealed,
        onRevealedChange = onRevealedChange,
        onFullSwipeCommit = onFullSwipeCommit,
        secondaryOverlay = secondaryOverlay,
        modifier = modifier,
    ) {
        Box(modifier = Modifier.fillMaxWidth()) {
            when (entry.variant) {
                ThreadListV2RowVariant.CARD -> ThreadListV2CardRow(
                    entry = entry,
                    onOpenThread = openOrCloseSwipe,
                    onLongPress = openContextMenu,
                    onOpenPullRequest = onOpenPullRequest,
                    onDismissWoke = onDismissWoke,
                    liveTickNowMs = liveTickNowMs,
                )
                ThreadListV2RowVariant.SLIM -> ThreadListV2SlimRow(
                    entry = entry,
                    onOpenThread = openOrCloseSwipe,
                    onLongPress = openContextMenu,
                )
            }
            if (menuExpanded) {
                val resolvedEntries = remember(resolveMenuEntries, menuEntries) {
                    resolveMenuEntries?.invoke() ?: menuEntries
                }
                if (resolvedEntries.isNotEmpty()) {
                    ThreadRowContextMenu(
                        expanded = true,
                        entries = resolvedEntries,
                        onDismiss = onDismissMenu,
                        onAction = onRowAction,
                    )
                }
            }
        }
    }
}

/** True for the row of the thread that is open beside the list. */
@Composable
private fun ThreadSummary.isBesideList(): Boolean {
    val open = LocalThreadBesideList.current ?: return false
    return open.environmentId == environmentId && rawThreadIdOf(open.threadId) == rawThreadIdOf(id)
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ThreadListV2CardRow(
    entry: ThreadListV2Entry.ThreadRow,
    onOpenThread: () -> Unit,
    onLongPress: (() -> Unit)?,
    onOpenPullRequest: (GoatRoute) -> Unit,
    onDismissWoke: (() -> Unit)?,
    liveTickNowMs: Long? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val isOpen = entry.thread.isBesideList()
    val narrowSidebar = LocalAdaptiveDetailState.current?.let { it.usesSplitView && it.listPaneWidth in 1f..310f } == true
    val horizontalPad = if (narrowSidebar) 12.dp else 20.dp
    val isReceded = !isOpen && (entry.status == ThreadListStatus.WORKING || entry.status == ThreadListStatus.WAITING)
    val navigator = LocalGoatNavigator.current
    val nestPad = (entry.depth * ROW_NESTING_INDENT_DP).dp
    val prControl = entry.prControl?.takeIf { navigator.canDraw(it.route) }
    val slots = LocalThreadRowSlots.current

    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(if (isOpen) colors.navSelectedIndicator else colors.screen)
            .padding(start = nestPad),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .alpha(if (isReceded) 0.55f else 1f)
                .heightIn(min = GoatTokens.MinTouchTarget)
                .combinedClickable(
                    role = Role.Button,
                    onClick = onOpenThread,
                    onLongClick = onLongPress,
                )
                .semantics { if (isOpen) selected = true }
                .describeHiddenSlots(slots, entry, prControl, onOpenPullRequest)
                .padding(horizontal = horizontalPad, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            if (slots != null) {
                SlottedThreadRowLines(slots, entry, prControl, colors, onOpenPullRequest) {
                    CardTrailingCluster(entry, colors, onDismissWoke, liveTickNowMs, hidesTime = true)
                }
                return@Column
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                ProviderMark(
                    providerId = entry.providerId,
                    providerHistory = entry.providerHistory,
                    tint = colors.foregroundMuted,
                )
                Text(
                    text = entry.thread.title,
                    style = MaterialTheme.typography.bodyLarge.copy(
                        fontWeight = when {
                            isReceded -> FontWeight.Normal
                            entry.isUnread -> FontWeight.SemiBold
                            else -> FontWeight.Medium
                        },
                    ),
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                CardTrailingCluster(
                    entry = entry,
                    colors = colors,
                    onDismissWoke = onDismissWoke,
                    liveTickNowMs = liveTickNowMs,
                )
            }

            CardMetadataLine(
                entry = entry,
                prControl = prControl,
                colors = colors,
                onOpenPullRequest = onOpenPullRequest,
                narrowSidebar = narrowSidebar,
            )
        }
        if (entry.showTrailingDivider) {
            HorizontalDivider(
                modifier = Modifier.padding(start = horizontalPad),
                thickness = GoatTokens.BorderWidth,
                color = colors.divider,
            )
        }
    }
}

@Composable
private fun CardTrailingCluster(
    entry: ThreadListV2Entry.ThreadRow,
    colors: GoatColorTokens,
    onDismissWoke: (() -> Unit)?,
    liveTickNowMs: Long? = null,
    hidesTime: Boolean = false,
) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (entry.hasQueuedMessages) {
            Icon(
                imageVector = Icons.AutoMirrored.Outlined.ScheduleSend,
                contentDescription = stringResource(R.string.thread_row_queued_message),
                tint = colors.foregroundMuted,
                modifier = Modifier.size(13.dp),
            )
        }
        if (entry.isPinned) {
            Icon(
                imageVector = Icons.Outlined.PushPin,
                contentDescription = stringResource(R.string.thread_row_pinned),
                tint = colors.foregroundMuted,
                modifier = Modifier.size(12.dp),
            )
        }
        when {
            entry.isWoke -> {
                val dismissWokeLabel = stringResource(R.string.thread_row_dismiss_woke)
                val wokeMod = if (onDismissWoke != null) {
                    Modifier
                        .clickable(role = Role.Button, onClick = onDismissWoke)
                        .semantics(mergeDescendants = true) {
                            contentDescription = dismissWokeLabel
                        }
                } else {
                    Modifier
                }
                Row(
                    modifier = wokeMod,
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(3.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.NotificationsActive,
                        contentDescription = null,
                        tint = colors.warning,
                        modifier = Modifier.size(13.dp),
                    )
                    Text(
                        text = stringResource(R.string.thread_row_woke),
                        style = MaterialTheme.typography.labelMedium.copy(
                            fontSize = 12.sp,
                            fontWeight = FontWeight.Bold,
                        ),
                        color = colors.warning,
                        maxLines = 1,
                    )
                }
            }

            entry.statusWord != null -> {
                val startedAt = entry.thread.activeRunStartedAtMs
                val effectiveDuration = if (!entry.isMachineOnline) {
                    null
                } else if (liveTickNowMs != null && startedAt != null) {
                    formatVisibleElapsedDuration(startedAt, liveTickNowMs)
                } else {
                    entry.workingDurationLabel
                }
                StatusWordBadge(
                    word = entry.statusWord,
                    durationLabel = effectiveDuration,
                    colors = colors,
                    machineReachability = entry.machineReachability,
                )
            }

            entry.timeLabel.isNotEmpty() && !hidesTime -> Text(
                text = entry.timeLabel,
                style = GoatTokens.TabularNumericStyle,
                color = colors.foregroundTertiary,
                maxLines = 1,
            )
        }
    }
}

/** Compact slim row for Snoozed and Settled shelves (`thread-list-v2-items.tsx:1311-1365`). */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ThreadListV2SlimRow(
    entry: ThreadListV2Entry.ThreadRow,
    onOpenThread: () -> Unit,
    onLongPress: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val isOpen = entry.thread.isBesideList()
    val narrowSidebar = LocalAdaptiveDetailState.current?.let { it.usesSplitView && it.listPaneWidth in 1f..310f } == true
    val horizontalPad = if (narrowSidebar) 12.dp else 20.dp
    val nestPad = (entry.depth * ROW_NESTING_INDENT_DP).dp
    val trailingText = entry.snoozeWakeLabel ?: entry.timeLabel

    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(if (isOpen) colors.navSelectedIndicator else colors.screen)
            .padding(start = nestPad),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .combinedClickable(
                    role = Role.Button,
                    onClick = onOpenThread,
                    onLongClick = onLongPress,
                )
                .semantics { if (isOpen) selected = true }
                .padding(horizontal = horizontalPad, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                ProviderMark(
                    providerId = entry.providerId,
                    providerHistory = entry.providerHistory,
                    tint = colors.foregroundMuted,
                )
                Text(
                    text = entry.thread.title,
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (entry.hasQueuedMessages) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Outlined.ScheduleSend,
                        contentDescription = stringResource(R.string.thread_row_queued_message),
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(13.dp),
                    )
                }
                if (trailingText.isNotEmpty()) {
                    Text(
                        text = trailingText,
                        style = GoatTokens.MonoStyle.copy(fontSize = 12.sp, lineHeight = 16.sp),
                        color = if (entry.isSnoozed) colors.foregroundMuted else colors.foregroundTertiary,
                        maxLines = 1,
                    )
                }
            }
            CardMetadataLine(entry, null, colors, NoOpOpenPullRequest, showMachine = false, narrowSidebar = narrowSidebar)
        }
        if (entry.showTrailingDivider) {
            HorizontalDivider(
                modifier = Modifier.padding(start = horizontalPad),
                thickness = GoatTokens.BorderWidth,
                color = colors.divider,
            )
        }
    }
}
