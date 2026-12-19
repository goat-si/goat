package si.goat.mobile.features.pullrequests.list

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import java.text.NumberFormat
import si.goat.mobile.features.pullrequests.data.PullRequestActor
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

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

/**
 * Capsule filter pill matching RN `ListFilterMenu.tsx` + iOS pill geometry with a 48dp touch target.
 */
@Composable
fun PullRequestFilterChip(
    label: String,
    selected: Boolean,
    accessibilityLabel: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    trailingChevron: Boolean = true,
) {
    val colors = GoatTheme.colors
    val container = if (selected) colors.primary else colors.groupedCard
    val content = if (selected) colors.onPrimary else colors.foreground

    Box(
        modifier = modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics(mergeDescendants = true) {
                this.contentDescription = accessibilityLabel
                this.selected = selected
            }
            .clickable(role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = RoundedCornerShape(50),
            color = container,
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 7.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelMedium,
                    color = content,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (trailingChevron) {
                    Icon(
                        imageVector = Icons.Rounded.KeyboardArrowDown,
                        contentDescription = null,
                        tint = content,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
        }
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
)

/**
 * Anchored menu with single-level submenu drill-in (matching Android's `AndroidAnchoredMenu`
 * used by `PullRequestListFilters.tsx` and `PullRequestSavedViewsMenu.tsx`).
 */
@Composable
fun PullRequestNestedMenu(
    expanded: Boolean,
    nodes: List<PullRequestMenuNode>,
    onDismiss: () -> Unit,
    onSelect: (String) -> Unit,
    title: String? = null,
) {
    var activeSubmenu by remember(expanded) { mutableStateOf<PullRequestMenuNode?>(null) }

    DropdownMenu(
        expanded = expanded,
        onDismissRequest = {
            activeSubmenu = null
            onDismiss()
        },
        containerColor = GoatTheme.colors.card,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
    ) {
        val current = activeSubmenu
        if (current != null) {
            DropdownMenuItem(
                text = {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                            contentDescription = "Back",
                            tint = GoatTheme.colors.foregroundMuted,
                            modifier = Modifier.size(18.dp),
                        )
                        Text(
                            text = current.title,
                            style = MaterialTheme.typography.labelLarge,
                            color = GoatTheme.colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                },
                onClick = { activeSubmenu = null },
            )
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = GoatTheme.colors.divider)
        } else if (!title.isNullOrEmpty()) {
            Text(
                text = title,
                style = MaterialTheme.typography.labelMedium,
                color = GoatTheme.colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
            )
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = GoatTheme.colors.divider)
        }

        val visibleNodes = current?.subactions ?: nodes
        visibleNodes.forEach { node ->
            val hasChildren = node.subactions.isNotEmpty()
            DropdownMenuItem(
                enabled = node.enabled,
                onClick = {
                    if (hasChildren) {
                        activeSubmenu = node
                    } else {
                        activeSubmenu = null
                        onDismiss()
                        onSelect(node.id)
                    }
                },
                leadingIcon = when {
                    node.isSearch -> {
                        {
                            Icon(
                                imageVector = Icons.Rounded.Search,
                                contentDescription = null,
                                tint = GoatTheme.colors.foregroundMuted,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                    node.dotColorHex != null -> {
                        { PullRequestLabelDot(colorHex = node.dotColorHex) }
                    }
                    else -> null
                },
                text = {
                    Text(
                        text = node.title,
                        style = MaterialTheme.typography.bodyLarge,
                        color = when {
                            !node.enabled -> GoatTheme.colors.foregroundTertiary
                            node.destructive -> GoatTheme.colors.danger
                            else -> GoatTheme.colors.foreground
                        },
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                },
                trailingIcon = when {
                    hasChildren -> {
                        {
                            Icon(
                                imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                                contentDescription = null,
                                tint = GoatTheme.colors.foregroundMuted,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                    node.checked -> {
                        {
                            Icon(
                                imageVector = Icons.Rounded.Check,
                                contentDescription = "Selected",
                                tint = GoatTheme.colors.foreground,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                    else -> null
                },
            )
        }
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
