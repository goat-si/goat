package si.goat.mobile.designsystem.components

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.R
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.res.painterResource

/** Focus card, RN features/workspace/InboxTabScreen.tsx:1115-1200. */
@Composable
fun GoatInboxActionCard(content: @Composable ColumnScope.() -> Unit) {
    val colors = GoatTheme.colors
    Surface(shape = RoundedCornerShape(20.dp), color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border), modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp), content = content)
    }
}

/** Expanded grouped row in RN InboxTabScreen.tsx:1362-1373. */
@Composable
fun GoatInboxExpanded(content: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxWidth().background(GoatTheme.colors.card).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp), content = content)
}

/** Focus identity and position, RN InboxTabScreen.tsx:1073-1089. */
@Composable
fun GoatInboxFocusHeader(threadAndMachine: String, position: String) {
    val colors = GoatTheme.colors
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(8.dp).background(colors.attention, CircleShape))
        Icon(painterResource(R.drawable.ic_goat_bots), contentDescription = null, modifier = Modifier.size(18.dp), tint = colors.foregroundMuted)
        Text(threadAndMachine, Modifier.weight(1f), style = MaterialTheme.typography.labelMedium,
            color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(position, style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
    }
}

/** RN approval and submission buttons, InboxTabScreen.tsx:1395-1447, 1525-1543. */
@Composable
fun GoatInboxActionPill(label: String, primary: Boolean, enabled: Boolean, modifier: Modifier = Modifier, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Surface(shape = CircleShape, color = if (primary) colors.primary else colors.groupedCard,
        border = if (primary) null else BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.alpha(if (enabled) 1f else .5f)) {
        Box(Modifier.heightIn(min = GoatTokens.MinTouchTarget).clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 8.dp), contentAlignment = Alignment.Center) {
            Text(label, style = MaterialTheme.typography.labelMedium, color = if (primary) colors.onPrimary else colors.foreground)
        }
    }
}

/** Question answer row, RN features/threads/PendingUserInputBody.tsx:131-181. */
@Composable
fun GoatInboxQuestionOption(label: String, detail: String?, selected: Boolean, multi: Boolean, enabled: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val interaction = if (multi) Modifier.toggleable(selected, enabled = enabled, role = Role.Checkbox) { onClick() }
        else Modifier.selectable(selected, enabled = enabled, role = Role.RadioButton, onClick = onClick)
    Surface(shape = RoundedCornerShape(16.dp), color = if (selected) colors.primary.copy(alpha = .1f) else colors.screen,
        border = BorderStroke(GoatTokens.BorderWidth, if (selected) colors.primary else colors.border),
        modifier = Modifier.fillMaxWidth().alpha(if (enabled) 1f else .5f)) {
        Row(interaction.heightIn(min = 48.dp).padding(horizontal = 14.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.Center) {
                Text(label, style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                if (!detail.isNullOrBlank()) Text(detail, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
            if (selected) Icon(Icons.Outlined.CheckCircle, contentDescription = null, modifier = Modifier.size(18.dp), tint = colors.primary)
        }
    }
}

/** RN InboxTabScreen.tsx:1159-1173, 1499-1522. */
@Composable
fun GoatInboxCustomAnswer(value: String, label: String, placeholder: String, enabled: Boolean, multiline: Boolean, onChange: (String) -> Unit) {
    val colors = GoatTheme.colors
    Surface(shape = RoundedCornerShape(16.dp), color = colors.screen,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border), modifier = Modifier.fillMaxWidth().alpha(if (enabled) 1f else .5f)) {
        BasicTextField(value = value, onValueChange = onChange, enabled = enabled, singleLine = !multiline,
            textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.foreground),
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).semantics { contentDescription = label }
                .padding(horizontal = 14.dp, vertical = 12.dp),
            decorationBox = { inner -> Box { if (value.isEmpty()) Text(placeholder, color = colors.foregroundMuted, style = MaterialTheme.typography.bodyMedium); inner() } })
    }
}

/** RN staged approval row, InboxTabScreen.tsx:1261-1292. */
@Composable
fun GoatInboxUndo(title: String, label: String, accessibilityLabel: String, onUndo: () -> Unit) {
    val colors = GoatTheme.colors
    Row(Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget)
        .semantics { contentDescription = accessibilityLabel; liveRegion = LiveRegionMode.Polite }
        .clickable(role = Role.Button, onClick = onUndo).padding(horizontal = 16.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
        Text(title, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
        Text(label, style = MaterialTheme.typography.labelMedium, color = colors.foreground)
    }
}

/** Secondary thread link in RN InboxTabScreen.tsx:1574-1584. */
@Composable
fun GoatInboxLink(label: String, expanded: Boolean? = null, onClick: () -> Unit) {
    val state = expanded?.let { stringResource(if (it) R.string.inbox_queue_expanded else R.string.inbox_queue_collapsed) }
    Text(label, Modifier.heightIn(min = GoatTokens.MinTouchTarget).clickable(onClick = onClick)
        .semantics { if (state != null) stateDescription = state }
        .wrapContentHeight(Alignment.CenterVertically), color = GoatTheme.colors.foregroundMuted,
        style = MaterialTheme.typography.labelMedium, textDecoration = TextDecoration.Underline)
}

/** RN InboxTabScreen.tsx:1352-1360, 1564-1572. */
@Composable
fun GoatInboxError(message: String, modifier: Modifier = Modifier) {
    Text(message, modifier.semantics { liveRegion = LiveRegionMode.Assertive },
        color = GoatTheme.colors.danger, style = MaterialTheme.typography.bodySmall)
}
