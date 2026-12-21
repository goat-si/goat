package si.goat.mobile.features.threads.list

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Drafts
import androidx.compose.material.icons.outlined.MoreHoriz
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource
import java.util.Locale
import si.goat.mobile.features.threads.formatLaunchGroupSummary
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatDashedFooterButton
import si.goat.mobile.designsystem.components.GoatListSectionHeader
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private const val LAUNCH_GROUP_INDENT_DP = 16

/**
 * Collapsible `> Bots · N running` section header rendered above Priority matching RN
 * `ThreadListBotsFold.tsx:38-58`.
 */
@Composable
internal fun ThreadListV2BotsFoldHeader(
    entry: ThreadListV2Entry.BotsFoldHeader,
    onToggle: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val label = stringResource(R.string.threads_bots_running, entry.count)
    val a11y = stringResource(R.string.threads_bots_running_a11y, entry.count)
    val stateDesc = stringResource(if (entry.expanded) R.string.settings_suite_expanded else R.string.settings_suite_collapsed)
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(role = Role.Button, onClick = onToggle)
            .semantics(mergeDescendants = true) {
                contentDescription = a11y
                stateDescription = stateDesc
            }
            .padding(horizontal = 20.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(
            imageVector = if (entry.expanded) Icons.Rounded.KeyboardArrowDown else Icons.AutoMirrored.Rounded.KeyboardArrowRight,
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(14.dp),
        )
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium,
            color = colors.foregroundTertiary,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (entry.runningThreadKeys.isNotEmpty()) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                entry.runningThreadKeys.take(8).forEach { _ ->
                    Box(
                        modifier = Modifier
                            .size(6.dp)
                            .clip(CircleShape)
                            .background(colors.statusOnline),
                    )
                }
            }
        }
    }
}

/** Expanded row inside `> Bots · N running` matching RN `BotsFoldRows` (`ThreadListBotsFold.tsx:64-93`). */
@Composable
internal fun ThreadListV2BotsFoldRow(
    entry: ThreadListV2Entry.BotsFoldRow,
    onOpenThread: () -> Unit,
    modifier: Modifier = Modifier,
    liveTickNowMs: Long? = null,
) {
    val colors = GoatTheme.colors
    val subtitle = if (!entry.machineLabel.isNullOrBlank()) {
        "${entry.botName} · ${entry.machineLabel}"
    } else {
        entry.botName
    }
    val elapsed = liveTickNowMs?.let { now ->
        entry.thread.activeRunStartedAtMs?.let { started -> formatVisibleElapsedDuration(started, now) }
    } ?: entry.thread.workingDurationLabel
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(role = Role.Button, onClick = onOpenThread)
            .padding(horizontal = 20.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Box(
            modifier = Modifier
                .size(8.dp)
                .clip(CircleShape)
                .background(colors.statusOnline),
        )
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = entry.thread.title.ifBlank { stringResource(R.string.threads_untitled) },
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundTertiary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (!elapsed.isNullOrBlank()) {
            Text(
                text = elapsed,
                style = GoatTokens.TabularNumericStyle.copy(fontSize = 12.sp),
                color = colors.foregroundMuted,
                maxLines = 1,
            )
        }
    }
}

/**
 * Priority section header with count and overflow menu (Mark all as read, Clear read threads)
 * matching RN `ThreadListV2PriorityHeader`
 * (`features/threads/thread-list-v2-priority-header.tsx:27-125`).
 *
 * When [entry.hasPrioritySeam] is false (unbound client), the menu button is hidden rather than
 * showing controls whose actions cannot run.
 */
@Composable
internal fun ThreadListV2PriorityHeader(
    entry: ThreadListV2Entry.PriorityHeader,
    onMarkAllRead: () -> Unit,
    onClearRead: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var menuExpanded by remember { mutableStateOf(false) }

    GoatListSectionHeader(
        label = stringResource(R.string.threads_section_priority_count, entry.count),
        modifier = modifier,
        trailing = if (entry.hasPrioritySeam) {
            {
                Box {
                    IconButton(
                        onClick = { menuExpanded = true },
                        modifier = Modifier.size(GoatTokens.MinTouchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.MoreHoriz,
                            contentDescription = stringResource(R.string.threads_priority_actions),
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                    DropdownMenu(
                        expanded = menuExpanded,
                        onDismissRequest = { menuExpanded = false },
                        containerColor = colors.card,
                    ) {
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.threads_priority_mark_all_read), color = colors.foreground) },
                            leadingIcon = {
                                Icon(
                                    imageVector = Icons.Outlined.Drafts,
                                    contentDescription = null,
                                    tint = colors.foregroundMuted,
                                    modifier = Modifier.size(18.dp),
                                )
                            },
                            enabled = entry.canMarkAllRead,
                            onClick = {
                                menuExpanded = false
                                onMarkAllRead()
                            },
                        )
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.threads_priority_clear_read), color = colors.foreground) },
                            leadingIcon = {
                                Icon(
                                    imageVector = Icons.Outlined.Check,
                                    contentDescription = null,
                                    tint = colors.foregroundMuted,
                                    modifier = Modifier.size(18.dp),
                                )
                            },
                            enabled = entry.canClearRead,
                            onClick = {
                                menuExpanded = false
                                onClearRead()
                            },
                        )
                    }
                }
            }
        } else {
            null
        },
    )
}

/**
 * Collapsible shelf header (`Working`, `Snoozed`, `Settled`) matching RN `ThreadListV2ShelfHeader`
 * (`features/threads/thread-list-v2-shelf-header.tsx:20-67`).
 */
@Composable
internal fun ThreadListV2ShelfHeader(
    entry: ThreadListV2Entry.ShelfHeader,
    onToggle: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val localizedKind = when (entry.kind) {
        ThreadListV2ShelfKind.WORKING -> stringResource(R.string.threads_section_working)
        ThreadListV2ShelfKind.SNOOZED -> stringResource(R.string.threads_section_snoozed)
        ThreadListV2ShelfKind.SETTLED -> stringResource(R.string.threads_section_settled)
    }
    val kindName = entry.kind.label.lowercase()
    val noun = if (entry.count == 1) "thread" else "threads"
    GoatListSectionHeader(
        label = if (entry.expanded) localizedKind else "$localizedKind (${entry.count})",
        modifier = modifier,
        snoozedTone = entry.kind == ThreadListV2ShelfKind.SNOOZED,
        expanded = entry.expanded,
        disabled = entry.disabled,
        accessibilityLabel = "${entry.count} $kindName $noun",
        accessibilityHint = if (entry.expanded) {
            "Collapses the $kindName threads."
        } else {
            "Expands the $kindName threads."
        },
        onToggle = onToggle,
    )
}

/**
 * Folded launched-threads summary row nested under its launcher row matching RN
 * `ThreadListV2LaunchGroupRow` (`features/threads/thread-list-v2-group-rows.tsx:46-90`).
 */
@Composable
internal fun ThreadListV2LaunchGroupRow(
    entry: ThreadListV2Entry.LaunchGroupRow,
    onToggle: (parentKey: String, expanded: Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val config = LocalConfiguration.current
    val activeLocale = if (!config.locales.isEmpty) config.locales[0] ?: Locale.getDefault() else Locale.getDefault()
    val displayLabel = remember(entry.kindCounts, entry.label, activeLocale) {
        if (entry.kindCounts.totalCount > 0) formatLaunchGroupSummary(entry.kindCounts, activeLocale) else entry.label
    }
    val startPad = ((entry.depth + 1) * LAUNCH_GROUP_INDENT_DP + 4).dp
    Box(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .alpha(if (entry.disabled) 0.5f else 1f)
            .clickable(
                enabled = !entry.disabled,
                role = Role.Button,
                onClickLabel = "${if (entry.expanded) "Collapses" else "Expands"} the threads this thread launched.",
                onClick = { onToggle(entry.parentKey, entry.expanded) },
            )
            .semantics(mergeDescendants = true) {
                contentDescription = "Launched threads: $displayLabel"
                stateDescription = if (entry.expanded) "Expanded" else "Collapsed"
            }
            .padding(start = startPad, end = 20.dp, top = 4.dp, bottom = 4.dp),
        contentAlignment = Alignment.CenterStart,
    ) {
        Row(
            modifier = Modifier
                .clip(CircleShape)
                .background(colors.groupedCard)
                .border(BorderStroke(GoatTokens.BorderWidth, colors.border), CircleShape)
                .padding(horizontal = 10.dp, vertical = 5.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(
                imageVector = if (entry.expanded) Icons.Rounded.KeyboardArrowDown else Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(14.dp),
            )
            Text(
                text = displayLabel,
                style = GoatTokens.TabularNumericStyle.copy(fontSize = 12.sp),
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (entry.states.isNotEmpty()) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(3.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    entry.states.take(8).forEach { state ->
                        val dotColor = when (state) {
                            ThreadListV2LaunchChildState.WORKING -> colors.foregroundMuted
                            ThreadListV2LaunchChildState.ATTENTION -> colors.focus
                            ThreadListV2LaunchChildState.FINISHED -> colors.statusOnline
                        }
                        Box(
                            modifier = Modifier
                                .size(6.dp)
                                .clip(CircleShape)
                                .background(dotColor),
                        )
                    }
                }
            }
        }
    }
}

/**
 * Pagination row inside an expanded launch group matching RN `ThreadListV2LaunchMoreRow`
 * (`features/threads/thread-list-v2-group-rows.tsx:92-115`).
 */
@Composable
internal fun ThreadListV2LaunchMoreRow(
    entry: ThreadListV2Entry.LaunchMoreRow,
    onShowMore: (parentKey: String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val next = minOf(THREAD_LIST_V2_LAUNCH_PAGE, entry.hidden)
    val startPad = ((entry.depth + 1) * LAUNCH_GROUP_INDENT_DP + 18).dp
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = 36.dp)
            .clickable(role = Role.Button, onClick = { onShowMore(entry.parentKey) })
            .semantics(mergeDescendants = true) {
                contentDescription = "Show $next more of ${entry.hidden} launched threads"
            }
            .padding(start = startPad, end = 20.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = "+$next more",
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
            maxLines = 1,
        )
    }
}

/**
 * List paging footer matching RN `ThreadListV2ShowMoreRow`
 * (`features/threads/thread-list-v2-group-rows.tsx:117-150`, `HomeScreen.tsx:1068-1072`).
 */
@Composable
internal fun ThreadListV2ShowMoreFooter(
    paging: ThreadListV2PagingState,
    onLoadMore: () -> Unit,
    onShowLess: () -> Unit,
    modifier: Modifier = Modifier,
) {
    if (!paging.isVisible) return
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(top = 6.dp, bottom = 8.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        paging.primaryLabel?.let { label ->
            GoatDashedFooterButton(
                label = label,
                busy = paging.isLoading,
                accessibilityHint = paging.primaryAccessibilityHint,
                onClick = onLoadMore,
            )
        }
        if (paging.canShowLess) {
            GoatDashedFooterButton(
                label = "Show less",
                onClick = onShowLess,
            )
        }
    }
}
