package si.goat.mobile.designsystem.components.fleet

import si.goat.mobile.designsystem.components.GoatSearchClearButton
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.runtime.setValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.getValue
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme

/** RN features/fleet/FleetSwitcherSheet.tsx:374-413. */
@Composable
internal fun FleetSearchField(value: String, onValueChange: (String) -> Unit, label: String, clearLabel: String) {
    val colors = GoatTheme.colors
    var focused by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)
        .clip(RoundedCornerShape(16.dp)).background(colors.card).border(1.dp, colors.border, RoundedCornerShape(16.dp))
        .heightIn(min = 48.dp).padding(start = 12.dp), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Icon(Icons.Outlined.Search, null, Modifier.size(18.dp), tint = colors.foregroundMuted)
        BasicTextField(value = value, onValueChange = onValueChange, singleLine = true,
            textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.foreground), cursorBrush = SolidColor(colors.foreground),
            keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false),
            modifier = Modifier.weight(1f).onFocusChanged { focused = it.isFocused }.semantics { contentDescription = label },
            decorationBox = { inner -> Box { if (value.isEmpty()) Text(label, color = colors.foregroundMuted, style = MaterialTheme.typography.bodyMedium); inner() } })
        GoatSearchClearButton(value, focused, onClear = { onValueChange("") }, clearLabel = clearLabel)
    }
}

/** RN features/fleet/FleetSwitcherSheet.tsx:416-451. */
@Composable
internal fun FleetFilterPill(label: String, count: Int, active: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val background = if (active) colors.primary else colors.groupedCard
    val foreground = if (active) colors.onPrimary else colors.foreground
    Row(Modifier.heightIn(min = 48.dp).clip(CircleShape).background(background)
        .border(1.dp, if (active) colors.primary else colors.border, CircleShape)
        .clickable(role = Role.Button, onClick = onClick)
        .semantics(mergeDescendants = true) { contentDescription = "$label $count"; selected = active }
        .padding(horizontal = 12.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(label, style = MaterialTheme.typography.labelMedium, color = foreground)
        Text(count.toString(), style = MaterialTheme.typography.labelMedium, color = if (active) foreground else colors.foregroundMuted)
    }
}

/** RN features/fleet/FleetSwitcherSheet.tsx:146-257. */
@Composable
internal fun FleetMachineRow(label: String, meta: String, dot: androidx.compose.ui.graphics.Color, isSelected: Boolean,
    onSelect: () -> Unit, pinLabel: String? = null, pinned: Boolean = false, onTogglePin: (() -> Unit)? = null,
    hubLabel: String? = null, metaColor: androidx.compose.ui.graphics.Color = GoatTheme.colors.foregroundMuted) {
    val colors = GoatTheme.colors
    Row(Modifier.fillMaxWidth().background(if (isSelected) colors.secondarySurface else colors.screen), verticalAlignment = Alignment.CenterVertically) {
        Row(Modifier.weight(1f).heightIn(min = 64.dp).clickable(role = Role.Button, onClick = onSelect)
            .semantics(mergeDescendants = true) { contentDescription = "$label, $meta"; selected = isSelected }
            .padding(horizontal = 16.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Box(Modifier.size(10.dp).clip(CircleShape).background(dot))
            Column(Modifier.weight(1f)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(label, Modifier.weight(1f, fill = false), style = MaterialTheme.typography.bodyLarge, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (hubLabel != null) Text(hubLabel, Modifier.clip(CircleShape).background(colors.groupedCard).padding(horizontal = 6.dp, vertical = 2.dp), style = MaterialTheme.typography.labelSmall, color = colors.foregroundMuted, maxLines = 1)
                }
                Text(meta, style = MaterialTheme.typography.bodySmall, color = metaColor, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            if (isSelected) Icon(Icons.Outlined.Check, null, Modifier.size(18.dp), tint = colors.foreground)
        }
        if (pinLabel != null && onTogglePin != null) IconButton(onClick = onTogglePin, modifier = Modifier.semantics { selected = pinned }) {
            val tint = if (pinned) colors.foreground else colors.foregroundMuted
            Box(Modifier.size(18.dp), contentAlignment = Alignment.Center) {
                Icon(Icons.Outlined.PushPin, pinLabel, Modifier.size(18.dp), tint = tint)
                if (pinned) Canvas(Modifier.size(18.dp)) {
                    drawLine(colors.screen, Offset(2.dp.toPx(), 2.dp.toPx()), Offset(size.width - 2.dp.toPx(), size.height - 2.dp.toPx()), strokeWidth = 3.dp.toPx())
                    drawLine(tint, Offset(2.dp.toPx(), 2.dp.toPx()), Offset(size.width - 2.dp.toPx(), size.height - 2.dp.toPx()), strokeWidth = 1.5.dp.toPx())
                }
            }
        }
    }
}
