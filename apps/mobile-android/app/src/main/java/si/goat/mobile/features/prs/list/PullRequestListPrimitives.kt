package si.goat.mobile.features.prs.list

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import java.text.NumberFormat
import si.goat.mobile.designsystem.components.GoatPillChip
import si.goat.mobile.designsystem.components.GoatPillIcon
import si.goat.mobile.designsystem.components.GoatPillLabel
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.components.GoatMenuGroup
import si.goat.mobile.designsystem.components.GoatMenuItem
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Parses a validated 6-hex label color string (e.g. `"#3DDC84"` or `"3DDC84"`) into a Compose [Color].
 */
internal fun parseLabelHexColor(color: String?): Color? {
    val normalized = PullRequestListLogic.pullRequestLabelColor(color) ?: return null
    val rgb = normalized.removePrefix("#").toLongOrNull(16) ?: return null
    return Color(0xFF000000L or rgb)
}

/**
 * Port of `apps/mobile/src/features/pull-requests/PullRequestLabelDot.tsx:4-11`.
 * Uncolored labels reserve the same 10dp space so label names line up in pickers.
 */
@Composable
fun PullRequestLabelDot(
    colorHex: String?,
    modifier: Modifier = Modifier,
) {
    val dotColor = parseLabelHexColor(colorHex) ?: Color.Transparent
    Box(
        modifier = modifier
            .size(10.dp)
            .clip(CircleShape)
            .background(dotColor),
    )
}

/**
 * Port of `apps/mobile/src/features/pull-requests/PullRequestSectionHeading.tsx:4-6`.
 */
@Composable
fun PullRequestSectionHeading(
    text: String,
    modifier: Modifier = Modifier,
) {
    Text(
        text = text,
        style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
        color = GoatTheme.colors.foreground,
        modifier = modifier.semantics { heading() },
    )
}

/**
 * Port of `apps/mobile/src/features/pull-requests/PullRequestEntryRow.tsx:4-17`.
 */
@Composable
fun PullRequestEntryRow(
    leading: @Composable () -> Unit,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    Row(
        modifier = modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Box(
            modifier = Modifier.width(32.dp),
            contentAlignment = Alignment.TopCenter,
        ) {
            leading()
        }
        Box(modifier = Modifier.weight(1f)) {
            content()
        }
    }
}

/**
 * Port of `apps/mobile/src/features/pull-requests/PullRequestPresentation.tsx:46-66`.
 * Keeps text >= 12.sp to respect the native Android typography floor.
 */
@Composable
fun PullRequestAvatar(
    actor: PullRequestActor?,
    modifier: Modifier = Modifier,
    size: Dp = 20.dp,
) {
    val initial = actor?.login?.firstOrNull()?.uppercaseChar()?.toString() ?: "?"
    Box(
        modifier = modifier
            .size(size)
            .clip(CircleShape)
            .background(GoatTheme.colors.groupedCard),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = initial,
            style = MaterialTheme.typography.labelMedium,
            color = GoatTheme.colors.foregroundMuted,
            maxLines = 1,
        )
    }
}

/**
 * Port of `apps/mobile/src/features/pull-requests/PullRequestPresentation.tsx:68-95`.
 */
@Composable
fun PullRequestDiffStats(
    additions: Int,
    deletions: Int,
    modifier: Modifier = Modifier,
    compact: Boolean = true,
) {
    val formatter = remember { NumberFormat.getIntegerInstance() }
    Row(
        modifier = modifier,
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (!compact || additions > 0) {
            Text(
                text = "+${formatter.format(additions)}",
                style = GoatTokens.TabularNumericStyle,
                color = GoatTheme.colors.diffAddForeground,
                maxLines = 1,
            )
        }
        if (!compact || deletions > 0) {
            Text(
                text = "−${formatter.format(deletions)}",
                style = GoatTokens.TabularNumericStyle,
                color = GoatTheme.colors.diffRemoveForeground,
                maxLines = 1,
            )
        }
    }
}

/**
 * Port of `apps/mobile/src/features/pull-requests/PullRequestPresentation.tsx:34-44`.
 */
@Composable
fun PullRequestConflictBadge(
    surfaceColor: Color,
    modifier: Modifier = Modifier,
) {
    Box(
        modifier = modifier
            .offset(x = 4.dp, y = 4.dp)
            .size(14.dp)
            .clip(CircleShape)
            .background(surfaceColor),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = Icons.Rounded.Warning,
            contentDescription = null,
            tint = GoatTheme.colors.danger,
            modifier = Modifier.size(12.dp),
        )
    }
}

/** Filter chip of the pull request list (RN PullRequestListFilters.tsx). */
@Composable
fun PullRequestFilterChip(
    label: String,
    selected: Boolean,
    accessibilityLabel: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    leadingIcon: ImageVector? = null,
    trailingChevron: Boolean = true,
) {
    val tr = appCopy()
    GoatPillChip(selected, onClick, modifier, tr(accessibilityLabel)) { colors ->
        leadingIcon?.let { GoatPillIcon(it, colors.content) }
        GoatPillLabel(label, colors.content)
        if (trailingChevron) GoatPillIcon(Icons.Rounded.KeyboardArrowDown, colors.muted)
    }
}

/** One entry in [PullRequestNestedMenu], supporting submenus, checkmarks, search icon, and label dots. */
data class PullRequestMenuNode(
    val id: String,
    val title: String,
    val checked: Boolean = false,
    val enabled: Boolean = true,
    val destructive: Boolean = false,
    val isSearch: Boolean = false,
    val dotColorHex: String? = null,
    val subactions: List<PullRequestMenuNode> = emptyList(),
    /** The title is a name a person chose, so it is never translated. */
    val isName: Boolean = false,
)

/**
 * Menu with submenus (lane A4's [GoatMenu]), for the filter and saved-view menus RN draws with
 * AndroidAnchoredMenu (PullRequestListFilters.tsx, PullRequestSavedViewsMenu.tsx). Label colour dots are not
 * drawn: [GoatMenuAction] has no tinted icon yet (asked of lane A4).
 */
@Composable
fun PullRequestNestedMenu(
    expanded: Boolean,
    nodes: List<PullRequestMenuNode>,
    onDismiss: () -> Unit,
    onSelect: (String) -> Unit,
    title: String? = null,
) {
    val tr = appCopy()
    GoatMenu(
        expanded = expanded,
        onDismissRequest = onDismiss,
        items = remember(nodes, onSelect, tr) { pullRequestMenuItems(nodes, tr, onSelect) },
        title = title?.takeIf { it.isNotEmpty() }?.let { tr(it) },
    )
}

/** The shared menu rows for [nodes]: nodes with subactions open a submenu. */
internal fun pullRequestMenuItems(
    nodes: List<PullRequestMenuNode>,
    copy: (String) -> String = { it },
    onSelect: (String) -> Unit,
): List<GoatMenuItem> =
    nodes.map { node ->
        val title = if (node.isName) node.title else copy(node.title)
        if (node.subactions.isNotEmpty()) {
            GoatMenuGroup(id = node.id, items = pullRequestMenuItems(node.subactions, copy, onSelect), title = title)
        } else {
            GoatMenuAction(
                id = node.id,
                title = title,
                onClick = { onSelect(node.id) },
                icon = if (node.isSearch) Icons.Rounded.Search else null,
                enabled = node.enabled,
                selected = node.checked,
                destructive = node.destructive,
            )
        }
    }

/** Helper for rendering a compact badge row inside cards/headers. */
@Composable
internal fun CompactInlineRow(
    modifier: Modifier = Modifier,
    spacing: Dp = 6.dp,
    content: @Composable RowScope.() -> Unit,
) {
    Row(
        modifier = modifier,
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing),
        content = content,
    )
}
