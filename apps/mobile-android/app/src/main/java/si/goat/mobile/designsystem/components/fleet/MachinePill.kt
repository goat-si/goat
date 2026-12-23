package si.goat.mobile.designsystem.components.fleet

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ExpandMore
import androidx.compose.material.icons.outlined.Laptop
import androidx.compose.material.icons.outlined.Storage
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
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
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatPillChip
import si.goat.mobile.designsystem.components.GoatPillCount
import si.goat.mobile.designsystem.components.GoatPillIcon
import si.goat.mobile.designsystem.components.GoatPillLabel
import si.goat.mobile.core.transport.FleetPillDot
import si.goat.mobile.core.transport.fleetPillPresentation

/** RN apps/mobile/src/features/fleet/MachinePill.tsx:27-79. */
@Composable
fun MachinePill(machineName: String?, onlineCount: Int, totalCount: Int, needsYouCount: Int = 0,
    active: Boolean = false, compact: Boolean = false, onClick: (() -> Unit)?) {
    val colors = GoatTheme.colors
    val presentation = fleetPillPresentation(machineName, onlineCount, totalCount, needsYouCount)
    val label = if (totalCount == 0) stringResource(R.string.fleet_pair) else machineName ?: stringResource(R.string.fleet_all_machines)
    val description = if (totalCount == 0) label else stringResource(R.string.fleet_pill_a11y, label, onlineCount, totalCount)
    val dot = when (presentation.dot) { FleetPillDot.MUTED -> colors.foregroundMuted; FleetPillDot.ATTENTION -> colors.attention; FleetPillDot.ONLINE -> colors.statusOnline }
    if (compact) {
        // The chip of a filter strip is as tall as its neighbours. The Bots header keeps the taller pill below.
        GoatPillChip(selected = active, onClick = onClick, modifier = Modifier.widthIn(max = 260.dp), accessibilityLabel = description) { parts ->
            Box(Modifier.size(8.dp).clip(CircleShape).background(dot))
            GoatPillIcon(if (presentation.serverIcon) Icons.Outlined.Storage else Icons.Outlined.Laptop, parts.muted)
            GoatPillLabel(label, parts.content, Modifier.weight(1f, false))
            if (totalCount > 0) GoatPillCount("· $onlineCount/$totalCount", parts.content)
            if (onClick != null) GoatPillIcon(Icons.Outlined.ExpandMore, parts.muted)
        }
        return
    }
    Row(Modifier.heightIn(min = GoatTokens.MinTouchTarget).clip(CircleShape)
        .background(if (active) colors.primary else colors.groupedCard)
        .then(if (onClick != null) Modifier.clickable(role = Role.Button, onClick = onClick) else Modifier)
        .semantics(mergeDescendants = true) { contentDescription = description; selected = active }
        .padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Box(Modifier.size(8.dp).clip(CircleShape).background(dot))
        Icon(if (presentation.serverIcon) Icons.Outlined.Storage else Icons.Outlined.Laptop,
            null, Modifier.size(16.dp), tint = if (active) colors.onPrimary else colors.foregroundMuted)
        Text(label,
            style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis,
            color = if (active) colors.onPrimary else colors.foreground, modifier = Modifier.weight(1f, false))
        if (totalCount > 0) Text("· $onlineCount/$totalCount", maxLines = 1,
            style = MaterialTheme.typography.labelLarge, color = if (active) colors.onPrimary else colors.foreground)
        if (onClick != null) Icon(Icons.Outlined.ExpandMore, null, Modifier.size(16.dp), tint = if (active) colors.onPrimary else colors.foregroundMuted)
    }
}
