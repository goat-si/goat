package si.goat.mobile.designsystem.components

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material.icons.outlined.KeyboardArrowUp
import androidx.compose.material.icons.outlined.Inbox
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.R

/** Filter and mode pills in RN features/workspace/InboxTabScreen.tsx:842-865, 920-948. */
@Composable
fun GoatInboxPill(label: String, active: Boolean, count: Int? = null, enabled: Boolean = true, role: Role = Role.Button, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val fill = if (active) colors.primary else colors.groupedCard
    val foreground = if (active) colors.onPrimary else colors.foreground
    Row(Modifier.heightIn(min = GoatTokens.MinTouchTarget).alpha(if (enabled) 1f else 0.5f).clip(CircleShape).background(fill)
        .clickable(enabled = enabled, role = role, onClick = onClick)
        .semantics(mergeDescendants = true) { selected = active }
        .padding(horizontal = 12.dp, vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(label, style = MaterialTheme.typography.labelMedium, color = foreground)
        if (count != null) Text(count.toString(), style = MaterialTheme.typography.labelMedium,
            color = if (active) foreground else colors.foregroundMuted)
    }
}

/**
 * Segmented Grouped/Focus mode switch matching RN `InboxTabScreen.tsx:850-885`:
 * white bordered capsule track (`colors.card`) with a soft-gray active segment (`colors.groupedCard`).
 */
@Composable
fun GoatInboxModeSwitch(
    groupedLabel: String,
    focusLabel: String,
    isGrouped: Boolean,
    onSelectGrouped: () -> Unit,
    onSelectFocus: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = CircleShape,
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier,
    ) {
        Row(
            modifier = Modifier
                .selectableGroup()
                .padding(3.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            GoatInboxModeSegment(groupedLabel, selected = isGrouped, onClick = onSelectGrouped)
            GoatInboxModeSegment(focusLabel, selected = !isGrouped, onClick = onSelectFocus)
        }
    }
}

@Composable
private fun GoatInboxModeSegment(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val fill = if (selected) colors.groupedCard else Color.Transparent
    val textColor = if (selected) colors.foreground else colors.foregroundMuted
    val weight = if (selected) FontWeight.SemiBold else FontWeight.Medium
    Box(
        modifier = Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clip(CircleShape)
            .background(fill)
            .clickable(role = Role.Tab, onClick = onClick)
            .semantics(mergeDescendants = true) { this.selected = selected }
            .padding(horizontal = 14.dp, vertical = 8.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium.copy(fontWeight = weight),
            color = textColor,
        )
    }
}

/** Machine group in RN features/workspace/InboxTabScreen.tsx:1230-1250: white header over soft-gray rows. */
@Composable
fun GoatInboxGroup(label: String, count: Int, content: @Composable () -> Unit) {
    val colors = GoatTheme.colors
    Surface(shape = RoundedCornerShape(20.dp), color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border), modifier = Modifier.fillMaxWidth()) {
        Column {
            Row(Modifier.fillMaxWidth().background(colors.card).padding(horizontal = 16.dp, vertical = 10.dp),
                horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                Text(label, Modifier.weight(1f), style = MaterialTheme.typography.labelMedium,
                    color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(count.toString(), style = MaterialTheme.typography.labelMedium, color = colors.attention)
            }
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
            content()
        }
    }
}

/** Empty queue in RN features/workspace/InboxTabScreen.tsx:812-826. */
@Composable
fun GoatInboxEmpty(modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    Box(modifier.fillMaxSize().padding(horizontal = 40.dp), contentAlignment = Alignment.Center) {
        Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Icon(Icons.Outlined.Inbox, null, Modifier.size(36.dp), tint = colors.foregroundMuted)
            Text(stringResource(R.string.inbox_queue_empty), style = MaterialTheme.typography.titleMedium, color = colors.foreground,
                textAlign = TextAlign.Center)
            Text(stringResource(R.string.inbox_queue_empty_detail),
                style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted,
                textAlign = TextAlign.Center)
        }
    }
}

/** Filtered-empty card in RN features/workspace/InboxTabScreen.tsx:1060-1070. */
@Composable
fun GoatInboxNoMatches() {
    val colors = GoatTheme.colors
    Surface(shape = RoundedCornerShape(20.dp), color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border), modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(stringResource(R.string.inbox_queue_no_match), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            Text(stringResource(R.string.inbox_queue_no_match_detail),
                style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
        }
    }
}

/** Loading placeholders in RN features/workspace/InboxTabScreen.tsx:147-169. */
@Composable
fun GoatInboxLoadingSkeleton(label: String = stringResource(R.string.inbox_queue_loading)) {
    val colors = GoatTheme.colors
    Column(Modifier.semantics(mergeDescendants = true) {
        contentDescription = label
        progressBarRangeInfo = ProgressBarRangeInfo.Indeterminate
    }, verticalArrangement = Arrangement.spacedBy(12.dp)) {
        repeat(3) {
            Surface(shape = RoundedCornerShape(20.dp), color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border), modifier = Modifier.fillMaxWidth()) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                        Box(Modifier.size(16.dp).background(colors.groupedCard, CircleShape))
                        Box(Modifier.width(144.dp).height(12.dp).background(colors.groupedCard, CircleShape))
                    }
                    Box(Modifier.width(224.dp).height(16.dp).background(colors.groupedCard, CircleShape))
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Box(Modifier.width(96.dp).height(36.dp).background(colors.groupedCard, CircleShape))
                        Box(Modifier.width(80.dp).height(36.dp).background(colors.groupedCard, CircleShape))
                    }
                }
            }
        }
    }
}

/** Unreachable-machine summary in RN features/workspace/InboxTabScreen.tsx:1009-1056. */
@Composable
fun GoatInboxUnreachable(count: Int, expanded: Boolean, messages: List<String>, onToggle: () -> Unit) {
    val colors = GoatTheme.colors
    val stateLabel = stringResource(if (expanded) R.string.inbox_queue_expanded else R.string.inbox_queue_collapsed)
    Surface(shape = RoundedCornerShape(20.dp), color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border), modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(role = Role.Button, onClick = onToggle)
                .semantics { stateDescription = stateLabel },
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Box(Modifier.size(8.dp).background(colors.danger, CircleShape))
                Text(if (count == 1) stringResource(R.string.inbox_queue_one_unreachable) else stringResource(R.string.inbox_queue_unreachable, count),
                    Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                Icon(if (expanded) Icons.Outlined.KeyboardArrowUp else Icons.Outlined.KeyboardArrowDown,
                    contentDescription = null, tint = colors.foregroundMuted)
            }
            if (expanded) {
                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
                Text(stringResource(R.string.inbox_queue_unreachable_detail), color = colors.danger)
                messages.forEach { Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
            }
        }
    }
}

/** Single expandable row in RN features/workspace/InboxTabScreen.tsx:1320-1360. */
@Composable
fun GoatInboxRow(title: String, subtitle: String, kind: String, expanded: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val stateLabel = stringResource(if (expanded) R.string.inbox_queue_expanded else R.string.inbox_queue_collapsed)
    Row(Modifier.fillMaxWidth().heightIn(min = 56.dp)
        .semantics(mergeDescendants = true) {
            contentDescription = "$title, $kind"
            stateDescription = stateLabel
        }
        .clickable(role = Role.Button, onClick = onClick).padding(horizontal = 16.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        androidx.compose.foundation.layout.Box(Modifier.size(8.dp).background(colors.attention, CircleShape))
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyMedium, color = colors.foreground,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Icon(if (expanded) Icons.Outlined.KeyboardArrowUp else Icons.Outlined.KeyboardArrowDown,
            contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(18.dp))
    }
}
