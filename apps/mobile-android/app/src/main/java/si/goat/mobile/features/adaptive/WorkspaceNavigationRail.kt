package si.goat.mobile.features.adaptive

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Menu
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.collapse
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.expand
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.lerp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.navigation.WorkspaceTab

/**
 * The split's navigation rail (RN AndroidWorkspaceNavigation.android.tsx with the native rail it drives,
 * GoatWorkspaceNavigationModule.kt:276-560): a menu button that widens the rail over the list with a scrim,
 * "New thread" only on Threads and disabled without a hub, the four tabs, and Settings pinned at the bottom.
 * Selecting a destination always closes the menu. The caller draws it in a box that spans the workspace while
 * [expanded], and routes Back to [onExpandedChange] first.
 */
@Composable
internal fun WorkspaceNavigationRail(
    compactRail: Boolean,
    selected: RailDestination,
    inboxBadgeCount: Int,
    showSettings: Boolean,
    newThreadEnabled: Boolean,
    onNewThread: (() -> Unit)?,
    onSelect: (RailDestination) -> Unit,
    expanded: Boolean,
    onExpandedChange: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val progress by animateFloatAsState(targetValue = if (expanded) 1f else 0f, label = "rail-menu")
    val railWidth = androidRailWidth(if (compactRail) 0f else ANDROID_LARGE_TABLET_MIN_WIDTH).dp
    val expandedWidth = androidExpandedRailWidth(compactRail).dp
    val inset = if (compactRail) 6.dp else 12.dp
    val menuSize = if (compactRail) 40.dp else 48.dp
    val iconSize = if (compactRail) 21.dp else 24.dp
    val closeLabel = stringResource(R.string.adaptive_rail_close)
    val navigationLabel = stringResource(R.string.adaptive_rail_navigation)
    Box(modifier.fillMaxSize()) {
        if (progress > 0f) {
            Box(
                Modifier
                    .fillMaxSize()
                    .graphicsLayer { alpha = progress }
                    .background(MaterialTheme.colorScheme.scrim.copy(alpha = SCRIM_ALPHA))
                    .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null) { onExpandedChange(false) }
                    .semantics { contentDescription = closeLabel },
            )
        }
        Column(
            Modifier
                .fillMaxHeight()
                .width(lerp(railWidth, expandedWidth, progress))
                .shadow(6.dp * progress, RAIL_EXPANDED_SHAPE, clip = false)
                .background(colors.navSurface, RAIL_EXPANDED_SHAPE)
                .windowInsetsPadding(WindowInsets.statusBars)
                .windowInsetsPadding(WindowInsets.navigationBars)
                .padding(bottom = 8.dp)
                .selectableGroup(),
        ) {
            // As tall as the list header so the menu lines up with the header's actions.
            Box(Modifier.height(GoatTokens.HeaderRowHeight).padding(start = inset), contentAlignment = Alignment.CenterStart) {
                IconButton(
                    onClick = { onExpandedChange(!expanded) },
                    modifier = Modifier.size(menuSize).semantics {
                        contentDescription = if (expanded) closeLabel else navigationLabel
                        if (expanded) collapse { onExpandedChange(false); true } else expand { onExpandedChange(true); true }
                    },
                ) {
                    Icon(Icons.Rounded.Menu, contentDescription = null, modifier = Modifier.size(iconSize), tint = colors.foregroundMuted)
                }
            }
            BoxWithConstraints(Modifier.weight(1f)) {
                val showNewThread = onNewThread != null && selected == RailDestination.Tab(WorkspaceTab.THREADS)
                val vertical = computeRailVerticalLayout(
                    availableHeight = maxHeight.value,
                    compactRail = compactRail,
                    hasNewThread = showNewThread,
                    primaryTabCount = WorkspaceTab.FIXED_ORDER.size,
                    hasSettings = showSettings,
                )
                Column(Modifier.fillMaxHeight().verticalScroll(rememberScrollState())) {
                    if (showNewThread && onNewThread != null) {
                        RailNewThreadButton(compactRail, progress, inset, expandedWidth, newThreadEnabled) {
                            onExpandedChange(false)
                            onNewThread()
                        }
                    }
                    Spacer(Modifier.height(vertical.topGap.dp))
                    WorkspaceTab.FIXED_ORDER.forEach { tab ->
                        RailItem(
                            label = stringResource(tab.labelRes),
                            iconRes = tab.iconRes,
                            badgeCount = if (tab == WorkspaceTab.INBOX) inboxBadgeCount else 0,
                            selected = selected == RailDestination.Tab(tab),
                            compactRail = compactRail,
                            progress = progress,
                            inset = inset,
                            railWidth = railWidth,
                            expandedWidth = expandedWidth,
                        ) {
                            onExpandedChange(false)
                            onSelect(RailDestination.Tab(tab))
                        }
                    }
                    if (vertical.bottomSpacer > 0f) Spacer(Modifier.height(vertical.bottomSpacer.dp))
                    if (showSettings) {
                        RailItem(
                            label = stringResource(R.string.settings_title),
                            iconRes = R.drawable.ic_goat_settings,
                            badgeCount = 0,
                            selected = selected == RailDestination.Settings,
                            compactRail = compactRail,
                            progress = progress,
                            inset = inset,
                            railWidth = railWidth,
                            expandedWidth = expandedWidth,
                        ) {
                            onExpandedChange(false)
                            onSelect(RailDestination.Settings)
                        }
                    }
                }
            }
        }
    }
}

/** The collapsed action widens with the rail and shows its "New thread" label (GoatWorkspaceNavigationModule.kt:383-420). */
@Composable
private fun RailNewThreadButton(
    compactRail: Boolean,
    progress: Float,
    inset: Dp,
    expandedWidth: Dp,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val fabSize = if (compactRail) 40.dp else 48.dp
    val iconSize = if (compactRail) 20.dp else 24.dp
    val label = stringResource(R.string.action_new_thread)
    Surface(
        onClick = onClick,
        enabled = enabled,
        shape = if (compactRail) RoundedCornerShape(12.dp) else MaterialTheme.shapes.large,
        color = colors.primary,
        contentColor = colors.onPrimary,
        shadowElevation = if (compactRail) 1.dp else 3.dp,
        modifier = Modifier
            .padding(start = inset, top = if (compactRail) 6.dp else 10.dp)
            .height(fabSize)
            .width(lerp(fabSize, expandedWidth - inset * 2, progress))
            .alpha(if (enabled) 1f else DISABLED_ALPHA)
            .semantics { contentDescription = label },
    ) {
        Row(Modifier.padding(start = (fabSize - iconSize) / 2).clipToBounds(), verticalAlignment = Alignment.CenterVertically) {
            Icon(painterResource(R.drawable.ic_goat_new_thread), contentDescription = null, modifier = Modifier.size(iconSize))
            RailLabel(label, progress, Color.Unspecified)
        }
    }
}

/** A destination whose indicator stretches from a circle into a pill as the rail widens (GoatWorkspaceNavigationModule.kt:428-470). */
@Composable
private fun RailItem(
    label: String,
    iconRes: Int,
    badgeCount: Int,
    selected: Boolean,
    compactRail: Boolean,
    progress: Float,
    inset: Dp,
    railWidth: Dp,
    expandedWidth: Dp,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val visualSize = if (compactRail) 40.dp else 48.dp
    val touchHeight = if (compactRail) 48.dp else 52.dp
    val iconSize = if (compactRail) 21.dp else 24.dp
    val tint = if (selected) colors.foreground else colors.foregroundMuted
    val pending = if (badgeCount > 0) stringResource(R.string.adaptive_pending_badge, badgeCount) else null
    val description = if (pending != null) "$label, $pending" else label
    Box(
        Modifier
            .height(touchHeight)
            .width(lerp(railWidth, expandedWidth, progress))
            .selectable(selected = selected, role = Role.Tab, onClick = onClick)
            .semantics { contentDescription = description },
        contentAlignment = Alignment.CenterStart,
    ) {
        Box(
            Modifier
                .padding(start = inset)
                .height(visualSize)
                .width(lerp(visualSize, expandedWidth - inset * 2, progress))
                .clip(CircleShape)
                .background(if (selected) colors.navSelectedIndicator else Color.Transparent),
        ) {
            Row(Modifier.fillMaxHeight().padding(start = (visualSize - iconSize) / 2).clipToBounds(), verticalAlignment = Alignment.CenterVertically) {
                if (badgeCount > 0) {
                    BadgedBox(badge = {
                        Badge(
                            containerColor = colors.attention,
                            contentColor = if (colors.isDark) colors.screen else colors.card,
                        ) { Text(inboxBadgeText(badgeCount), maxLines = 1, softWrap = false) }
                    }) {
                        Icon(painterResource(iconRes), contentDescription = null, modifier = Modifier.size(iconSize), tint = tint)
                    }
                } else {
                    Icon(painterResource(iconRes), contentDescription = null, modifier = Modifier.size(iconSize), tint = tint)
                }
                RailLabel(label, progress, tint)
            }
        }
    }
}

@Composable
private fun RailLabel(text: String, progress: Float, color: Color) {
    Text(
        text = text,
        modifier = Modifier
            .padding(start = 12.dp)
            // Labels fade in over the second half of the widening (GoatWorkspaceNavigationModule.kt labelAlpha).
            .alpha(((progress - 0.5f) / 0.5f).coerceIn(0f, 1f))
            .clearAndSetSemantics {},
        color = color,
        style = MaterialTheme.typography.labelLarge,
        maxLines = 1,
        softWrap = false,
        overflow = TextOverflow.Ellipsis,
    )
}

private val RAIL_EXPANDED_SHAPE = RoundedCornerShape(topEnd = 16.dp, bottomEnd = 16.dp)
private const val DISABLED_ALPHA = 0.4f
private const val SCRIM_ALPHA = 0.32f
