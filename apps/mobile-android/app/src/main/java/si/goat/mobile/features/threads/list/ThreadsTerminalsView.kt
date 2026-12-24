package si.goat.mobile.features.threads.list

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.features.threads.ThreadsTerminalSummary
import si.goat.mobile.designsystem.components.GoatCountFilterChip
import si.goat.mobile.designsystem.components.GoatEmptyState
import si.goat.mobile.designsystem.components.GoatEmptyStateVariant
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.components.GoatPrimaryPillButton
import si.goat.mobile.designsystem.components.GoatSecondaryPillButton
import si.goat.mobile.designsystem.components.GoatSurfaceCard
import si.goat.mobile.designsystem.components.GoatSwipeActionRow
import si.goat.mobile.designsystem.components.GoatSwipeActionSpec
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.terminal.TerminalKey

/**
 * Threads tab Terminals roster replacing the thread list while the Terminals chip is on
 * (RN features/workspace/ThreadsTerminalsView.tsx:58-451, HomeScreen.tsx:245-272;
 * visual reference: native iOS `ThreadsTerminalsView.swift`).
 *
 * Passing null for [onNewTerminal] hides the "New terminal" and "Open new terminal" buttons;
 * passing null for [onOpenTerminal] renders terminal rows without a tap target.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ThreadsTerminalsView(
    terminals: List<ThreadsTerminalSummary>,
    connectedMachines: List<FleetMachine>,
    threadTitles: Map<String, String>,
    onNewTerminal: (() -> Unit)?,
    onOpenTerminal: ((ThreadsTerminalSummary) -> Unit)?,
    modifier: Modifier = Modifier,
    isRefreshing: Boolean = false,
    onRefresh: (() -> Unit)? = null,
    scrollToTopNonce: Int = 0,
    close: TerminalCloseActions? = null,
) {
    val colors = GoatTheme.colors
    var revealedRow by remember { mutableStateOf<TerminalKey?>(null) }
    var statusFilter by rememberSaveable { mutableStateOf(TerminalStatusFilter.ALL) }
    val listState = rememberLazyListState()
    LaunchedEffect(scrollToTopNonce) {
        if (scrollToTopNonce > 0) {
            listState.animateScrollToItem(0)
        }
    }

    val counts = countTerminalsByStatus(terminals)
    val filtered = filterTerminalsByStatus(terminals, statusFilter)
    val groups = groupTerminalsByMachine(filtered, connectedMachines)

    val listContent: @Composable (Modifier) -> Unit = { listModifier ->
        LazyColumn(
            state = listState,
            modifier = listModifier
                .fillMaxSize()
                .background(colors.screen),
            contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 10.dp, bottom = 96.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item(key = "terminals-header", contentType = "terminals-header") {
                TerminalsRosterHeaderCard(
                    connectedMachines = connectedMachines,
                    terminals = terminals,
                    onNewTerminal = onNewTerminal,
                )
            }

            close?.notice?.let { notice ->
                item(key = "terminals-close-notice", contentType = "terminals-close-notice") {
                    TerminalCloseNoticeBanner(notice, connectedMachines, close)
                }
            }

            if (terminals.isNotEmpty()) {
                item(key = "terminals-filter-chips", contentType = "terminals-filter-chips") {
                    TerminalsStatusFilterStrip(
                        selected = statusFilter,
                        counts = counts,
                        onSelect = { statusFilter = it },
                    )
                }
            }

            val exited = if (close == null) 0 else terminals.count { it.hasExited }
            if (exited > 0) {
                item(key = "terminals-close-exited", contentType = "terminals-close-exited") {
                    GoatSecondaryPillButton(
                        label = stringResource(R.string.b26_terminal_close_exited, exited),
                        compact = true,
                        onClick = { close?.onCloseExited?.invoke() },
                        modifier = Modifier.testTag("threads-terminals-close-exited"),
                    )
                }
            }

            when {
                terminals.isEmpty() -> {
                    item(key = "terminals-empty", contentType = "terminals-empty") {
                        GoatEmptyState(
                            title = stringResource(R.string.threads_terminals_empty_title),
                            detail = stringResource(R.string.threads_terminals_empty_detail),
                            variant = GoatEmptyStateVariant.CARD,
                            actionLabel = if (onNewTerminal != null) {
                                stringResource(R.string.threads_terminals_open_new)
                            } else {
                                null
                            },
                            actionIcon = if (onNewTerminal != null) Icons.Outlined.Terminal else null,
                            onAction = onNewTerminal,
                        )
                    }
                }

                groups.isEmpty() -> {
                    item(key = "terminals-filter-empty", contentType = "terminals-filter-empty") {
                        GoatSurfaceCard(
                            modifier = Modifier.testTag("threads-terminals-filter-empty"),
                            contentPadding = PaddingValues(16.dp),
                        ) {
                            Column(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                Text(
                                    text = stringResource(R.string.threads_terminals_filter_empty),
                                    style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp),
                                    color = colors.foregroundMuted,
                                    textAlign = TextAlign.Center,
                                )
                                GoatSecondaryPillButton(
                                    label = stringResource(R.string.threads_terminals_show_all),
                                    compact = true,
                                    onClick = { statusFilter = TerminalStatusFilter.ALL },
                                )
                            }
                        }
                    }
                }

                else -> {
                    items(
                        items = groups,
                        key = { "terminal-machine:${it.machine.id}" },
                        contentType = { "terminal-machine-group" },
                    ) { group ->
                        TerminalsMachineSection(
                            group = group,
                            threadTitles = threadTitles,
                            onOpenTerminal = onOpenTerminal,
                            close = close,
                            revealedRow = revealedRow,
                            onRevealRow = { revealedRow = it },
                        )
                    }
                }
            }
        }
    }

    if (onRefresh != null) {
        PullToRefreshBox(
            isRefreshing = isRefreshing,
            onRefresh = onRefresh,
            modifier = modifier
                .fillMaxSize()
                .background(colors.screen),
        ) {
            listContent(Modifier)
        }
    } else {
        listContent(modifier)
    }
}

@Composable
private fun TerminalsRosterHeaderCard(
    connectedMachines: List<FleetMachine>,
    terminals: List<ThreadsTerminalSummary>,
    onNewTerminal: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    val connectedSummary = when (connectedMachines.size) {
        0 -> stringResource(R.string.threads_terminals_no_machines_connected)
        1 -> stringResource(R.string.threads_terminals_one_machine_connected, connectedMachines[0].label)
        else -> stringResource(R.string.threads_terminals_many_machines_connected, connectedMachines.size.toString())
    }

    GoatSurfaceCard(
        modifier = Modifier.testTag("threads-terminals-header"),
        contentPadding = PaddingValues(12.dp),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                TerminalGlyphTile(
                    size = 34.dp,
                    iconSize = 16.dp,
                    cornerRadius = 9.dp,
                    tint = colors.foreground,
                )
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Text(
                        text = stringResource(R.string.threads_terminals),
                        style = MaterialTheme.typography.titleMedium.copy(
                            fontSize = 15.sp,
                            fontWeight = FontWeight.SemiBold,
                        ),
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(8.dp)
                                .clip(CircleShape)
                                .background(
                                    if (connectedMachines.isNotEmpty()) colors.statusOnline else colors.foregroundMuted,
                                ),
                        )
                        Text(
                            text = connectedSummary,
                            style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp),
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                if (onNewTerminal != null) {
                    GoatPrimaryPillButton(
                        label = stringResource(R.string.threads_terminals_new),
                        leadingIcon = Icons.Rounded.Add,
                        compact = true,
                        onClick = onNewTerminal,
                    )
                }
            }

            if (connectedMachines.size > 1) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    connectedMachines.forEach { machine ->
                        val machineCount = terminals.count { it.environmentId == machine.id }
                        Row(
                            modifier = Modifier
                                .clip(CircleShape)
                                .background(colors.groupedCard)
                                .padding(horizontal = 10.dp, vertical = 5.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(6.dp)
                                    .clip(CircleShape)
                                    .background(colors.statusOnline),
                            )
                            Text(
                                text = machine.label,
                                style = MaterialTheme.typography.labelMedium.copy(
                                    fontSize = 12.sp,
                                    fontWeight = FontWeight.Medium,
                                ),
                                color = colors.foreground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                text = machineCount.toString(),
                                style = GoatTokens.TabularNumericStyle.copy(fontSize = 12.sp),
                                color = colors.foregroundMuted,
                                maxLines = 1,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun TerminalsStatusFilterStrip(
    selected: TerminalStatusFilter,
    counts: TerminalStatusCounts,
    onSelect: (TerminalStatusFilter) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        GoatCountFilterChip(
            label = stringResource(R.string.threads_terminals_filter_all),
            count = counts.all,
            selected = selected == TerminalStatusFilter.ALL,
            onClick = { onSelect(TerminalStatusFilter.ALL) },
            modifier = Modifier.testTag("threads-terminals-filter-all"),
        )
        GoatCountFilterChip(
            label = stringResource(R.string.threads_terminals_filter_needs_you),
            count = counts.needsYou,
            selected = selected == TerminalStatusFilter.NEEDS_YOU,
            showAttentionDot = counts.needsYou > 0,
            onClick = { onSelect(TerminalStatusFilter.NEEDS_YOU) },
            modifier = Modifier.testTag("threads-terminals-filter-needs_you"),
        )
        GoatCountFilterChip(
            label = stringResource(R.string.threads_terminals_filter_running),
            count = counts.running,
            selected = selected == TerminalStatusFilter.RUNNING,
            onClick = { onSelect(TerminalStatusFilter.RUNNING) },
            modifier = Modifier.testTag("threads-terminals-filter-running"),
        )
        GoatCountFilterChip(
            label = stringResource(R.string.threads_terminals_filter_exited),
            count = counts.exited,
            selected = selected == TerminalStatusFilter.EXITED,
            onClick = { onSelect(TerminalStatusFilter.EXITED) },
            modifier = Modifier.testTag("threads-terminals-filter-exited"),
        )
    }
}

@Composable
private fun TerminalsMachineSection(
    group: TerminalMachineGroup,
    threadTitles: Map<String, String>,
    onOpenTerminal: ((ThreadsTerminalSummary) -> Unit)?,
    close: TerminalCloseActions?,
    revealedRow: TerminalKey?,
    onRevealRow: (TerminalKey?) -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(6.dp)
                    .clip(CircleShape)
                    .background(colors.statusOnline),
            )
            Text(
                text = group.machine.label,
                style = MaterialTheme.typography.labelMedium.copy(
                    fontSize = 12.sp,
                    fontWeight = FontWeight.Medium,
                ),
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Text(
                text = group.sessions.size.toString(),
                style = GoatTokens.TabularNumericStyle.copy(fontSize = 12.sp),
                color = colors.foregroundMuted,
            )
        }

        GoatSurfaceCard(contentPadding = PaddingValues(0.dp)) {
            group.sessions.forEachIndexed { index, summary ->
                if (index > 0) {
                    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
                }
                key(summary.key) {
                    TerminalRosterRow(
                        summary = summary,
                        threadTitles = threadTitles,
                        onClick = onOpenTerminal?.let { open -> { open(summary) } },
                        close = close,
                        revealed = revealedRow == summary.key,
                        onRevealedChange = { onRevealRow(if (it) summary.key else null) },
                    )
                }
            }
        }
    }
}

/** Opens with a tap. The close button, a swipe to the left and a long press all offer to close it. */
@Composable
private fun TerminalRosterRow(
    summary: ThreadsTerminalSummary,
    threadTitles: Map<String, String>,
    onClick: (() -> Unit)?,
    close: TerminalCloseActions?,
    revealed: Boolean,
    onRevealedChange: (Boolean) -> Unit,
) {
    val name = terminalRowHeadline(summary, threadTitles, fallbackTitle = stringResource(R.string.threads_terminals_fallback_thread))
    if (close == null) return TerminalRosterRowContent(summary, name, onClick, onLongPress = null)
    var menuOpen by remember { mutableStateOf(false) }
    val closeLabel = stringResource(R.string.action_close)
    val closeRow = {
        onRevealedChange(false)
        close.onClose(summary, name)
    }
    // Only the tray button closes. There is no full swipe, so a running terminal never ends by a flick.
    GoatSwipeActionRow(
        enabled = summary.environmentId !in close.readOnlyMachines,
        primaryAction = null,
        secondaryAction = GoatSwipeActionSpec(
            label = closeLabel,
            icon = Icons.Rounded.Close,
            accessibilityLabel = stringResource(R.string.b26_terminal_close_row_a11y, name),
            destructive = true,
            isPrimary = false,
            onClick = closeRow,
        ),
        compact = false,
        revealed = revealed,
        onRevealedChange = onRevealedChange,
        onFullSwipeCommit = {},
    ) {
        Row(modifier = Modifier.fillMaxWidth().background(GoatTheme.colors.card), verticalAlignment = Alignment.CenterVertically) {
            Box(modifier = Modifier.weight(1f)) {
                TerminalRosterRowContent(
                    summary = summary,
                    headline = name,
                    onClick = if (revealed) ({ onRevealedChange(false) }) else onClick,
                    onLongPress = { onRevealedChange(false); menuOpen = true },
                )
                GoatMenu(
                    expanded = menuOpen,
                    onDismissRequest = { menuOpen = false },
                    items = listOf(
                        GoatMenuAction(
                            id = "close",
                            title = closeLabel,
                            icon = Icons.Rounded.Close,
                            destructive = true,
                            onClick = closeRow,
                        ),
                    ),
                    title = name,
                )
            }
            TerminalRowCloseButton(
                name = name,
                allowed = summary.environmentId !in close.readOnlyMachines,
                onClick = closeRow,
                modifier = Modifier.testTag("threads-terminal-close-${summary.environmentId}-${summary.sessionId}"),
            )
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun TerminalRosterRowContent(
    summary: ThreadsTerminalSummary,
    headline: String,
    onClick: (() -> Unit)?,
    onLongPress: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    val badge = terminalRowStatusBadge(summary)
    val ended = badge.kind == TerminalRosterStatus.EXITED
    val folder = terminalBasename(summary.cwd) ?: summary.cwd
    val detail = terminalRowDetail(summary)
    val a11yLabel = stringResource(R.string.threads_terminals_row_a11y, headline, folder)
    val badgeLabel = localizedTerminalBadgeLabel(badge)

    val rowModifier = Modifier
        .fillMaxWidth()
        .heightIn(min = 60.dp)
        .testTag("threads-terminal-${summary.sessionId}")
        .semantics(mergeDescendants = true) { contentDescription = a11yLabel }
        .let { base ->
            when {
                onLongPress != null -> base.combinedClickable(role = Role.Button, onLongClick = onLongPress, onClick = onClick ?: {})
                onClick != null -> base.clickable(role = Role.Button, onClick = onClick)
                else -> base
            }
        }
        .padding(start = 12.dp, end = if (onLongPress == null) 12.dp else 0.dp, top = 10.dp, bottom = 10.dp)

    Row(
        modifier = rowModifier,
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        TerminalGlyphTile(
            size = 32.dp,
            iconSize = 15.dp,
            cornerRadius = 8.dp,
            tint = if (ended) colors.foregroundMuted else colors.foreground,
        )
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(
                text = headline,
                style = MaterialTheme.typography.bodyMedium.copy(
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Medium,
                ),
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = detail,
                style = MaterialTheme.typography.bodySmall.copy(
                    fontSize = 12.sp,
                    fontFamily = FontFamily.Monospace,
                ),
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Row(
            modifier = Modifier
                .clip(CircleShape)
                .background(colors.groupedCard)
                .padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            if (badge.kind == TerminalRosterStatus.NEEDS_YOU) {
                Box(
                    modifier = Modifier
                        .size(6.dp)
                        .clip(CircleShape)
                        .background(colors.focus),
                )
            }
            Text(
                text = badgeLabel,
                style = MaterialTheme.typography.labelMedium.copy(
                    fontSize = 12.sp,
                    fontWeight = FontWeight.Medium,
                ),
                color = if (ended) colors.foregroundMuted else colors.foreground,
                maxLines = 1,
            )
        }
    }
}

@Composable
private fun TerminalGlyphTile(
    size: Dp,
    iconSize: Dp,
    cornerRadius: Dp,
    tint: Color,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .size(size)
            .clip(RoundedCornerShape(cornerRadius))
            .background(colors.groupedCard),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = Icons.Outlined.Terminal,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(iconSize),
        )
    }
}

@Composable
private fun localizedTerminalBadgeLabel(badge: TerminalRowBadge): String = when (badge.label) {
    "Needs you" -> stringResource(R.string.threads_terminals_filter_needs_you)
    "Running" -> stringResource(R.string.threads_terminals_filter_running)
    "Ready" -> stringResource(R.string.threads_terminals_badge_ready)
    "Exited" -> stringResource(R.string.threads_terminals_filter_exited)
    "Error" -> stringResource(R.string.threads_terminals_badge_error)
    else -> badge.label
}
