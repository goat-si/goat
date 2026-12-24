package si.goat.mobile.navigation

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AddCircleOutline
import androidx.compose.material.icons.outlined.Dns
import androidx.compose.material.icons.outlined.LaptopMac
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MenuDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Fill
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.designsystem.components.GoatCapsuleDock
import si.goat.mobile.designsystem.components.GoatChip
import si.goat.mobile.designsystem.components.GoatDockComposer
import si.goat.mobile.designsystem.components.GoatDockItem
import si.goat.mobile.designsystem.components.GoatSvgPathParser
import si.goat.mobile.designsystem.components.GoatSvgViewBox
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.hairline
import si.goat.mobile.designsystem.theme.icon
import si.goat.mobile.designsystem.theme.iconMuted

private const val GOAT_MARK_HORNS_PATH =
    "M2.809 13.261 A4.65 4.65 0 0 1 11.1 9.054 L9.397 11.233 A3.45 3.45 0 0 0 2.809 13.261 Z " +
        "M 21.191 13.261 A 4.65 4.65 0 0 0 12.9 9.054 L 14.603 11.233 A 3.45 3.45 0 0 1 21.191 13.261 Z"
private const val GOAT_MARK_PEAK_PATH = "M7.814 16.508 L12 11.15 L16.186 16.508"
private val GOAT_MARK_INK_VIEWBOX = GoatSvgViewBox(minX = 2f, minY = 6.2f, width = 20f, height = 11.6f)

/**
 * Pure label helper matching RN `MachinePill.tsx:24-27`:
 * `"Pair machine"` when no hosts are paired, else `"<MachineName> · <online>/<total>"`
 * or `"All machines · <online>/<total>"`.
 */
internal fun formatMachinePillLabel(
    selectedMachineName: String?,
    onlineCount: Int,
    totalCount: Int,
): String {
    val safeTotal = totalCount.coerceAtLeast(0)
    if (safeTotal == 0) return "Pair machine"
    val safeOnline = onlineCount.coerceIn(0, safeTotal)
    val base = selectedMachineName?.takeIf { it.isNotBlank() } ?: "All machines"
    return "$base · $safeOnline/$safeTotal"
}

/**
 * 2D GOAT brand mark (direction B2 horns + peak, strictly 2D per DESIGN.md) + bold "GOAT"
 * wordmark + optional channel pill (`DEV`), matching `CompactBrandTitle.tsx` and Screenshot 1.
 */
@Composable
internal fun GoatBrandLockup(
    channelBadgeLabel: String? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier.semantics { heading() },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        GoatBrandMarkGlyph(height = 15.dp)
        Text(
            text = "GOAT",
            style = GoatType.HeaderTitle.copy(
                fontWeight = FontWeight.Bold,
                letterSpacing = 0.04.em,
            ),
            color = colors.foreground,
            maxLines = 1,
        )
        if (!channelBadgeLabel.isNullOrBlank()) {
            Box(
                modifier = Modifier
                    .clip(CircleShape)
                    .background(colors.focus.copy(alpha = if (colors.isDark) 0.22f else 0.12f))
                    .padding(horizontal = 6.dp, vertical = 1.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = channelBadgeLabel.uppercase(),
                    style = GoatType.Badge.copy(letterSpacing = 0.08.em),
                    color = colors.focus,
                    maxLines = 1,
                )
            }
        }
    }
}

@Composable
internal fun GoatBrandMarkGlyph(
    height: Dp = 15.dp,
    modifier: Modifier = Modifier,
) {
    val ink = GoatTheme.colors.foreground
    val horns = remember { GoatSvgPathParser.parse(GOAT_MARK_HORNS_PATH) }
    val peak = remember { GoatSvgPathParser.parse(GOAT_MARK_PEAK_PATH) }
    val width = height * (GOAT_MARK_INK_VIEWBOX.width / GOAT_MARK_INK_VIEWBOX.height)

    Canvas(modifier = modifier.size(width = width, height = height)) {
        val scale = minOf(size.width / GOAT_MARK_INK_VIEWBOX.width, size.height / GOAT_MARK_INK_VIEWBOX.height)
        val hornsPath = horns.toComposePath(GOAT_MARK_INK_VIEWBOX, size.width, size.height)
        drawPath(path = hornsPath, color = ink, style = Fill)
        drawPath(
            path = hornsPath,
            color = ink,
            style = Stroke(width = 0.6f * scale, join = StrokeJoin.Round),
        )
        val peakPath = peak.toComposePath(GOAT_MARK_INK_VIEWBOX, size.width, size.height)
        drawPath(
            path = peakPath,
            color = ink,
            style = Stroke(
                width = 2.3f * scale,
                cap = StrokeCap.Round,
                join = StrokeJoin.Round,
            ),
        )
    }
}

/**
 * Shared machine filter pill (`● 💻 All machines · 1/1 ▾`), matching RN `MachinePill.tsx`
 * across Threads, Inbox, and Bots (Screenshots 1, 2, 5, 6, 8).
 */
@Composable
internal fun HomeMachinePill(
    selectedMachineName: String?,
    onlineCount: Int,
    totalCount: Int,
    needsYouCount: Int,
    active: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val defaultAllMachinesLabel = stringResource(R.string.fleet_all_machines)
    val pairMachineLabel = stringResource(R.string.fleet_pair)
    val safeTotal = totalCount.coerceAtLeast(0)
    val label = if (safeTotal == 0) {
        pairMachineLabel
    } else {
        val safeOnline = onlineCount.coerceIn(0, safeTotal)
        val base = selectedMachineName?.takeIf { it.isNotBlank() } ?: defaultAllMachinesLabel
        "$base · $safeOnline/$safeTotal"
    }
    val dotColor = when {
        totalCount == 0 -> colors.iconMuted
        needsYouCount > 0 -> colors.attention
        onlineCount > 0 -> colors.statusOnline
        else -> colors.iconMuted
    }
    val machineIcon = if (totalCount > 1 && selectedMachineName == null) {
        Icons.Outlined.Dns
    } else {
        Icons.Outlined.LaptopMac
    }

    GoatChip(
        label = label,
        selected = active,
        glass = true,
        trailingIcon = Icons.Rounded.KeyboardArrowDown,
        leading = {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(8.dp)
                        .clip(CircleShape)
                        .background(dotColor),
                )
                Icon(
                    imageVector = machineIcon,
                    contentDescription = null,
                    tint = if (active) colors.onPrimary else colors.iconMuted,
                    modifier = Modifier.size(14.dp),
                )
            }
        },
        onClick = onClick,
        modifier = modifier,
    )
}

/**
 * Anchored opaque machine switcher popover menu opened from [HomeMachinePill] on Threads,
 * Inbox, and Bots.
 */
@Composable
internal fun HomeMachineFilterMenu(
    expanded: Boolean,
    hosts: List<HostConnectionSummary>,
    selectedMachineName: String?,
    onDismiss: () -> Unit,
    onSelectMachine: (String?) -> Unit,
    onPairMachine: () -> Unit,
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
            text = stringResource(R.string.fleet_machines),
            style = GoatType.Caption,
            color = colors.foregroundMuted,
            modifier = Modifier
                .padding(horizontal = 16.dp, vertical = 8.dp)
                .semantics { heading() },
        )
        DropdownMenuItem(
            text = {
                Text(
                    text = stringResource(R.string.fleet_all_machines),
                    style = GoatType.Body.copy(
                        fontWeight = if (selectedMachineName == null) FontWeight.SemiBold else FontWeight.Normal,
                    ),
                    color = colors.foreground,
                )
            },
            leadingIcon = {
                if (selectedMachineName == null) {
                    Icon(
                        imageVector = Icons.Rounded.Check,
                        contentDescription = null,
                        tint = colors.icon,
                        modifier = Modifier.size(18.dp),
                    )
                }
            },
            onClick = {
                onDismiss()
                onSelectMachine(null)
            },
            modifier = Modifier.semantics { selected = selectedMachineName == null },
            colors = MenuDefaults.itemColors(textColor = colors.foreground),
        )
        hosts.forEach { host ->
            val isSelected = selectedMachineName == host.name
            DropdownMenuItem(
                text = {
                    Column {
                        Text(
                            text = host.name,
                            style = GoatType.Body.copy(
                                fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                            ),
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            text = if (host.isOnline) host.endpointSummary else stringResource(R.string.threads_status_offline),
                            style = GoatType.Caption,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                },
                leadingIcon = {
                    if (isSelected) {
                        Icon(
                            imageVector = Icons.Rounded.Check,
                            contentDescription = null,
                            tint = colors.icon,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                },
                onClick = {
                    onDismiss()
                    onSelectMachine(host.name)
                },
                modifier = Modifier.semantics { selected = isSelected },
                colors = MenuDefaults.itemColors(textColor = colors.foreground),
            )
        }
        HorizontalDivider(
            thickness = GoatLayout.HairlineWidth,
            color = colors.hairline,
            modifier = Modifier.padding(vertical = 4.dp),
        )
        DropdownMenuItem(
            text = {
                Text(
                    text = stringResource(R.string.account_menu_pair_machine),
                    style = GoatType.Body,
                    color = colors.foreground,
                )
            },
            leadingIcon = {
                Icon(
                    imageVector = Icons.Outlined.AddCircleOutline,
                    contentDescription = null,
                    tint = colors.icon,
                    modifier = Modifier.size(18.dp),
                )
            },
            onClick = {
                onDismiss()
                onPairMachine()
            },
            colors = MenuDefaults.itemColors(textColor = colors.foreground),
        )
    }
}

/**
 * Floating 4-tab capsule dock mirroring RN `WorkspaceMuseDock.tsx` (Screenshots 1, 5, 6, 7, 8):
 * - Bots tab shows `"+ Message GOAT"` above the 4-tab strip.
 * - Threads tab shows `"+ New thread"` above the 4-tab strip.
 * - Inbox & Library tabs show the 4-tab strip alone.
 */
@Composable
internal fun HomeFloatingBottomDock(
    selectedTab: WorkspaceTab,
    needsYouCount: Int,
    onSelectTab: (WorkspaceTab) -> Unit,
    onCreateNewThread: () -> Unit,
    onMessageGoat: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val dockItems = WorkspaceTab.FIXED_ORDER.map { tab ->
        val label = stringResource(tab.labelRes)
        GoatDockItem(
            key = tab.route,
            label = label,
            icon = { tint ->
                Icon(
                    painter = painterResource(tab.iconRes),
                    contentDescription = null,
                    tint = tint,
                    modifier = Modifier.size(GoatLayout.DockGlyphSize),
                )
            },
            showsAttentionDot = tab.showsAttentionBadge(needsYouCount),
            accessibilityLabel = label,
            attentionLabel = stringResource(R.string.b29_home_needs_attention, needsYouCount),
        )
    }
    val composer = when (selectedTab) {
        WorkspaceTab.BOTS -> GoatDockComposer(
            placeholder = stringResource(R.string.b29_home_message_goat),
            onClick = onMessageGoat,
        )
        WorkspaceTab.THREADS -> GoatDockComposer(
            placeholder = stringResource(R.string.action_new_thread),
            onClick = onCreateNewThread,
        )
        WorkspaceTab.INBOX,
        WorkspaceTab.LIBRARY,
        -> null
    }

    GoatCapsuleDock(
        items = dockItems,
        selectedKey = selectedTab.route,
        onSelect = { item ->
            WorkspaceTab.FIXED_ORDER.firstOrNull { it.route == item.key }?.let(onSelectTab)
        },
        composer = composer,
        modifier = modifier,
    )
}
