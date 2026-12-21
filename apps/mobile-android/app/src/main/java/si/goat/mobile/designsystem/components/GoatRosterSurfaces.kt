package si.goat.mobile.designsystem.components

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.border
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.Alignment
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.selected
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.TextButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.theme.GoatTheme

/** RN features/workspace/BotsTabScreen.tsx:874-948. */
@Composable
fun GoatRosterInsetCard(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    val colors = GoatTheme.colors
    Surface(modifier = modifier.fillMaxWidth(), shape = RoundedCornerShape(20.dp),
        color = colors.card, border = BorderStroke(1.dp, colors.border)) {
        Column(Modifier.padding(16.dp), content = content)
    }
}

/** RN features/workspace/BotsTabScreen.tsx:738-740. */
@Composable
fun GoatRosterSectionHeader(label: String, modifier: Modifier = Modifier) {
    Text(label, modifier = modifier.padding(start = 20.dp, end = 20.dp, bottom = 4.dp),
        color = GoatTheme.colors.foregroundMuted, fontSize = 13.sp, fontWeight = FontWeight.Medium)
}

/** RN features/workspace/BotsRosterPending.tsx:109-155. */
@Composable
fun GoatRosterSkeleton(pinned: Int, rows: Int, more: Boolean, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    Column(modifier.fillMaxWidth().clearAndSetSemantics { }.padding(top = 12.dp)) {
        (0 until pinned).toList().chunked(3).forEach { line ->
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                line.forEach { slot ->
                    Column(horizontalAlignment = Alignment.CenterHorizontally) {
                        Box(Modifier.size(66.dp).clip(CircleShape).background(colors.secondarySurface))
                        Spacer(Modifier.height(10.dp))
                        Box(Modifier.size(width = 56.dp, height = 12.dp).clip(CircleShape).background(colors.groupedCard))
                        if (slot > 0) Spacer(Modifier.height(48.dp))
                        else if (pinned == 1 && rows == 0) Spacer(Modifier.height(18.dp))
                    }
                }
            }
            Spacer(Modifier.height(16.dp))
        }
        repeat(rows) {
            Row(Modifier.fillMaxWidth().heightIn(min = 64.dp).padding(horizontal = 20.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                Box(Modifier.size(34.dp).clip(CircleShape).background(colors.secondarySurface))
                Column(verticalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.weight(1f)) {
                    Box(Modifier.fillMaxWidth(.33f).height(12.dp).clip(CircleShape).background(colors.secondarySurface))
                    Box(Modifier.fillMaxWidth(.66f).height(12.dp).clip(CircleShape).background(colors.groupedCard))
                }
            }
        }
        if (more) Spacer(Modifier.height(48.dp))
    }
}

/** RN features/workspace/BotsTabScreen.tsx:249-318. */
@Composable
fun GoatRosterRow(name: String, subtitle: String, openLabel: String, needsYou: Boolean, working: Boolean, enabled: Boolean, avatar: @Composable () -> Unit,
    trailing: @Composable () -> Unit, onOpen: () -> Unit, modifier: Modifier = Modifier, canOpen: Boolean = true) {
    Row(modifier.fillMaxWidth().heightIn(min = 64.dp), verticalAlignment = Alignment.CenterVertically) {
        Row(Modifier.weight(1f).then(if (canOpen) Modifier.clickable(enabled = enabled, onClick = onOpen) else Modifier).semantics(mergeDescendants = true) { contentDescription = openLabel }.padding(start = 20.dp, top = 10.dp, bottom = 10.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
            avatar()
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(name, fontSize = 16.sp, fontWeight = FontWeight.SemiBold, color = GoatTheme.colors.foreground,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                GoatRosterStatus(subtitle, needsYou, working)
            }
            if (canOpen) Icon(Icons.AutoMirrored.Outlined.KeyboardArrowRight, null, Modifier.size(16.dp), tint = GoatTheme.colors.foregroundMuted)
        }
        trailing()
    }
}

/** RN features/workspace/BotsTabScreen.tsx:278-299; native roster GoatBotRosterCoreView.kt:206-220. */
@Composable
fun GoatRosterStatus(text: String, needsYou: Boolean, working: Boolean) {
    val colors = GoatTheme.colors
    if (!needsYou && !working) {
        Text(text, fontSize = 13.sp, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
    } else {
        Row(Modifier.clip(CircleShape).background(colors.groupedCard).border(1.dp, colors.border, CircleShape)
            .padding(horizontal = 10.dp, vertical = 3.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Box(Modifier.size(8.dp).clip(CircleShape).background(if (needsYou) colors.attention else colors.statusOnline))
            Text(text, fontSize = 13.sp, color = if (needsYou) colors.foreground else colors.foregroundMuted,
                fontWeight = if (needsYou) FontWeight.Medium else FontWeight.Normal, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** RN features/workspace/BotsTabScreen.tsx:240-245, 300-316. */
@Composable
fun GoatRosterPin(label: String, unpinText: String?, enabled: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    if (unpinText == null) {
        IconButton(onClick = onClick, enabled = enabled, modifier = Modifier.semantics { contentDescription = label }) {
            Icon(Icons.Outlined.PushPin, null, Modifier.size(15.dp), tint = colors.foregroundMuted.copy(alpha = if (enabled) 1f else .4f))
        }
    } else {
        TextButton(onClick = onClick, enabled = enabled, modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = label }) {
            Row(Modifier.clip(CircleShape).background(colors.groupedCard).border(1.dp, colors.border, CircleShape)
                .padding(horizontal = 10.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Icon(Icons.Outlined.PushPin, null, Modifier.size(14.dp), tint = colors.foregroundMuted)
                Text(unpinText, fontSize = 12.sp, color = colors.foregroundMuted)
            }
        }
    }
}

/** RN features/goat-bot/MobileBotProfileSheet.tsx:403-432. */
@Composable
fun GoatFaceChoice(label: String, isSelected: Boolean, enabled: Boolean, onClick: () -> Unit, face: @Composable () -> Unit) {
    Box(Modifier.size(48.dp).clip(CircleShape)
        .then(if (isSelected) Modifier.border(2.dp, GoatTheme.colors.foreground, CircleShape) else Modifier)
        .clickable(enabled = enabled, onClick = onClick)
        .semantics { contentDescription = label; selected = isSelected }, contentAlignment = Alignment.Center) { face() }
}

/** RN features/goat-bot/MobileBotProfileSheet.tsx:269-288, 590-604. */
@Composable
fun GoatRosterTextInput(value: String, onValueChange: (String) -> Unit, label: String,
    enabled: Boolean, modifier: Modifier = Modifier, placeholder: String? = null, singleLine: Boolean = true) {
    val colors = GoatTheme.colors
    androidx.compose.material3.OutlinedTextField(value = value, onValueChange = onValueChange, enabled = enabled,
        singleLine = singleLine, modifier = modifier.fillMaxWidth().semantics { contentDescription = label },
        placeholder = placeholder?.let { { Text(it) } }, shape = RoundedCornerShape(12.dp),
        colors = androidx.compose.material3.OutlinedTextFieldDefaults.colors(
            focusedBorderColor = colors.border, unfocusedBorderColor = colors.border,
            focusedContainerColor = colors.groupedCard, unfocusedContainerColor = colors.groupedCard))
}

/** RN features/workspace/BotsTabScreen.tsx:921-925. */
@Composable
fun GoatRosterIconWell(content: @Composable () -> Unit) {
    Box(Modifier.size(36.dp).clip(CircleShape).background(GoatTheme.colors.groupedCard),
        contentAlignment = Alignment.Center) { content() }
}
