package si.goat.mobile.features.newtask

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.NewTaskConnectionPhase
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/** RN Android grouped surfaces use a 28dp radius (`rounded-[28px] bg-grouped-card`, NewTaskRouteScreen.tsx:598). */
internal val NewTaskCardRadius: Dp = 28.dp

/** A header button: the iOS circle header button shape, 36dp inside a 48dp touch target. */
data class NewTaskHeaderAction(val icon: ImageVector, val label: String, val onClick: () -> Unit)

@Composable
internal fun NewTaskHeaderCircleButton(icon: ImageVector, label: String, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .size(GoatTokens.MinTouchTarget)
            .semantics(mergeDescendants = true) { contentDescription = label }
            .clickable(role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier.size(36.dp).clip(CircleShape).background(colors.groupedCard),
            contentAlignment = Alignment.Center,
        ) {
            Icon(icon, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(20.dp))
        }
    }
}

/** RN AppBar on Android (AndroidScreenHeader): back, centered title and subtitle, trailing actions. */
@Composable
internal fun NewTaskScreenHeader(
    title: String,
    onBack: () -> Unit,
    subtitle: String? = null,
    actions: List<NewTaskHeaderAction> = emptyList(),
    showDivider: Boolean = false,
    below: (@Composable ColumnScope.() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    Column(Modifier.fillMaxWidth().background(colors.screen).windowInsetsPadding(WindowInsets.statusBars)) {
        Row(
            modifier = Modifier.fillMaxWidth().height(GoatTokens.HeaderRowHeight).padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            NewTaskHeaderCircleButton(Icons.AutoMirrored.Rounded.ArrowBack, stringResource(R.string.action_back), onBack)
            Column(Modifier.weight(1f).padding(horizontal = 8.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.Bold),
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { heading() },
                )
                if (subtitle != null) {
                    Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            // Mirror the back slot so the title stays centered whatever the actions.
            Row(Modifier.widthIn(min = GoatTokens.MinTouchTarget), horizontalArrangement = Arrangement.End) {
                actions.forEach { NewTaskHeaderCircleButton(it.icon, it.label, it.onClick) }
            }
        }
        below?.invoke(this)
        if (showDivider) HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
    }
}

/** A rounded grouped card holding rows separated by hairlines. */
@Composable
internal fun NewTaskGroupedCard(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Column(
        modifier = modifier.fillMaxWidth().clip(RoundedCornerShape(NewTaskCardRadius)).background(GoatTheme.colors.groupedCard),
        content = content,
    )
}

@Composable
internal fun NewTaskRowDivider() {
    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = GoatTheme.colors.divider)
}

/** RN NavigationRow: leading icon, title, one-line subtitle and a chevron. */
@Composable
internal fun NewTaskNavigationRow(
    title: String,
    subtitle: String?,
    leading: @Composable () -> Unit,
    onClick: () -> Unit,
    enabled: Boolean = true,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 64.dp)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.size(28.dp), contentAlignment = Alignment.Center) { leading() }
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Bold), color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (!subtitle.isNullOrEmpty()) {
                Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundTertiary, modifier = Modifier.size(18.dp))
    }
}

/** RN SelectionRow / EnvironmentPickerRow: a radio row with a check on the selected one. */
@Composable
internal fun NewTaskSelectionRow(
    title: String,
    subtitle: String?,
    selected: Boolean,
    onClick: () -> Unit,
    leading: (@Composable () -> Unit)? = null,
    trailing: (@Composable () -> Unit)? = null,
    enabled: Boolean = true,
    modifier: Modifier = Modifier,
    /** Drawn before the subtitle, e.g. RN's inline ConnectionStatusDot. */
    subtitleLeading: (@Composable () -> Unit)? = null,
    /** RN opacity-50 for a row that cannot be picked (a fleet machine that is offline or needs an update). */
    dimmed: Boolean = false,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = 64.dp)
            .alpha(if (dimmed) 0.5f else 1f)
            .clickable(enabled = enabled, role = Role.RadioButton, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        leading?.invoke()
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium), color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (!subtitle.isNullOrEmpty()) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    subtitleLeading?.invoke()
                    Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
            }
        }
        if (selected) Icon(Icons.Rounded.Check, contentDescription = "Selected", tint = colors.foreground, modifier = Modifier.size(18.dp))
        trailing?.invoke()
    }
}

/** RN ComposerInlineControl: a quiet text control with an icon and an optional chevron. */
@Composable
internal fun NewTaskInlineControl(
    label: String,
    accessibilityLabel: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    showChevron: Boolean = true,
    enabled: Boolean = true,
    trailing: (@Composable () -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val tint = if (enabled) colors.foregroundMuted else colors.foregroundTertiary
    Row(
        modifier = modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clip(RoundedCornerShape(12.dp))
            .semantics(mergeDescendants = true) { contentDescription = accessibilityLabel }
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (icon != null) Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(14.dp))
        Text(label, style = MaterialTheme.typography.bodyMedium, color = tint, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
        if (showChevron) Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = tint, modifier = Modifier.size(12.dp))
        trailing?.invoke()
    }
}

/** A small dot for a machine that is not connected (RN ConnectionStatusDot state="error"). */
@Composable
internal fun NewTaskStatusDot(connected: Boolean) {
    val colors = GoatTheme.colors
    Box(Modifier.size(6.dp).clip(CircleShape).background(if (connected) colors.statusOnline else colors.danger))
}

/** RN ConnectionStatusDot statusDotTone (ConnectionStatusDot.tsx:9-41): online, attention while connecting, danger offline. */
@Composable
internal fun NewTaskPhaseDot(phase: NewTaskConnectionPhase) {
    val colors = GoatTheme.colors
    val color = when (phase) {
        NewTaskConnectionPhase.CONNECTED -> colors.statusOnline
        NewTaskConnectionPhase.CONNECTING, NewTaskConnectionPhase.RECONNECTING -> colors.attention
        NewTaskConnectionPhase.AVAILABLE, NewTaskConnectionPhase.UNSUPPORTED -> colors.foregroundMuted
        NewTaskConnectionPhase.OFFLINE, NewTaskConnectionPhase.ERROR -> colors.danger
    }
    Box(Modifier.size(6.dp).clip(CircleShape).background(color))
}

/** One button of an RN `Dialog.alert`. */
data class NewTaskAlertButton(val label: String, val onClick: () -> Unit = {})

/** An RN `Dialog.alert`: [buttons] in RN order, the first one is the cancel button; [onDismiss] runs when tapped away. */
data class NewTaskAlert(
    val title: String,
    val message: String?,
    val buttons: List<NewTaskAlertButton> = listOf(NewTaskAlertButton("OK")),
    val onDismiss: (() -> Unit)? = null,
)

@Composable
internal fun NewTaskAlertDialog(alert: NewTaskAlert, onDismiss: () -> Unit) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = { onDismiss(); alert.onDismiss?.invoke() },
        containerColor = colors.card,
        title = { Text(alert.title, color = colors.foreground) },
        text = alert.message?.let { message -> { Text(message, color = colors.foregroundMuted) } },
        confirmButton = {
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                alert.buttons.forEach { button ->
                    TextButton(onClick = { onDismiss(); button.onClick() }) { Text(button.label, color = colors.foreground) }
                }
            }
        },
    )
}

/** RN `Dialog.prompt` (Folder path): a text field with Cancel and a confirm button. */
@Composable
internal fun NewTaskPromptDialog(
    title: String,
    message: String,
    placeholder: String,
    confirmLabel: String,
    onConfirm: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    var value by rememberSaveable { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        title = { Text(title, color = colors.foreground) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(message, color = colors.foregroundMuted)
                OutlinedTextField(
                    value = value,
                    onValueChange = { value = it },
                    singleLine = true,
                    placeholder = { Text(placeholder) },
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.focus,
                        unfocusedBorderColor = colors.border,
                        focusedTextColor = colors.foreground,
                        unfocusedTextColor = colors.foreground,
                    ),
                )
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel", color = colors.foreground) } },
        confirmButton = { TextButton(onClick = { onDismiss(); onConfirm(value) }) { Text(confirmLabel, color = colors.foreground) } },
    )
}
