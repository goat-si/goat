package si.goat.mobile.ui.components.fleet

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ExpandMore
import androidx.compose.material.icons.outlined.Laptop
import androidx.compose.material.icons.outlined.Storage
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.core.FleetPillDot
import si.goat.mobile.core.fleetPillPresentation
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/** RN apps/mobile/src/features/fleet/MachinePill.tsx:27-79. */
@Composable
fun MachinePill(
    machineName: String?,
    onlineCount: Int,
    totalCount: Int,
    needsYouCount: Int = 0,
    active: Boolean = false,
    compact: Boolean = false,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val presentation = fleetPillPresentation(machineName, onlineCount, totalCount, needsYouCount)
    val label = if (totalCount == 0) stringResource(R.string.fleet_pair) else machineName ?: stringResource(R.string.fleet_all_machines)
    val description = if (totalCount == 0) label else stringResource(R.string.fleet_pill_a11y, label, onlineCount, totalCount)
    val dot = when (presentation.dot) {
        FleetPillDot.MUTED -> colors.foregroundMuted
        FleetPillDot.ATTENTION -> colors.attention
        FleetPillDot.ONLINE -> colors.statusOnline
    }
    val shape = if (compact) RoundedCornerShape(16.dp) else CircleShape
    val container = when {
        active -> colors.primary
        compact -> colors.card
        else -> colors.groupedCard
    }
    val border = if (compact && !active) BorderStroke(GoatTokens.BorderWidth, colors.border) else null

    Box(
        modifier = Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics(mergeDescendants = true) {
                contentDescription = description
                selected = active
            }
            .clickable(role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = shape,
            color = container,
            border = border,
        ) {
            Row(
                modifier = Modifier
                    .heightIn(min = if (compact) 34.dp else 40.dp)
                    .padding(horizontal = if (compact) 10.dp else 12.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(if (compact) 5.dp else 6.dp),
            ) {
                Box(Modifier.size(7.dp).clip(CircleShape).background(dot))
                Icon(
                    if (presentation.serverIcon) Icons.Outlined.Storage else Icons.Outlined.Laptop,
                    null,
                    Modifier.size(14.dp),
                    tint = if (active) colors.onPrimary else colors.foregroundMuted,
                )
                val textStyle = if (compact) {
                    MaterialTheme.typography.labelLarge.copy(fontSize = 13.sp, lineHeight = 18.sp)
                } else {
                    MaterialTheme.typography.labelLarge
                }
                Text(
                    text = label,
                    style = textStyle,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    color = if (active) colors.onPrimary else colors.foreground,
                    modifier = Modifier.widthIn(max = if (compact) 104.dp else 150.dp),
                )
                if (totalCount > 0) {
                    Text(
                        text = "· $onlineCount/$totalCount",
                        style = textStyle,
                        maxLines = 1,
                        color = if (active) colors.onPrimary.copy(alpha = 0.85f) else colors.foregroundMuted,
                    )
                }
                Icon(
                    Icons.Outlined.ExpandMore,
                    null,
                    Modifier.size(14.dp),
                    tint = if (active) colors.onPrimary else colors.foregroundMuted,
                )
            }
        }
    }
}
