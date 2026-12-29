package si.goat.mobile.features.threads.newtask

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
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
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.goatFloatingSurface
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.adaptive.AdaptiveDetailLeadingButton
import si.goat.mobile.features.adaptive.AdaptiveDetailLeadingKind
import si.goat.mobile.features.adaptive.rememberAdaptiveDetailLeadingKind
import si.goat.mobile.designsystem.theme.cardAlt
import si.goat.mobile.designsystem.theme.icon
import si.goat.mobile.designsystem.theme.iconMuted
import si.goat.mobile.designsystem.l10n.appCopy

/** RN grouped card radius (24dp, matching Environment, Choose project, and Branch screens). */
internal val NewTaskCardRadius: Dp = GoatRadius.InsetSection

/** A header button rendered inside a floating circular chrome surface. */
data class NewTaskHeaderAction(val icon: ImageVector, val label: String, val onClick: () -> Unit)

@Composable
internal fun NewTaskHeaderCircleButton(icon: ImageVector, label: String, onClick: () -> Unit) {
    GoatHeaderCircleButton(
        icon = icon,
        contentDescription = label,
        onClick = onClick,
    )
}

/** Floating capsule holding grouped trailing header icon buttons (e.g. New thread: terminal / files / git). */
@Composable
internal fun NewTaskHeaderActionPill(
    actions: List<NewTaskHeaderPillItem>,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    // Match GoatHeaderCircleButton's 15dp right visual inset (10dp row pad + 5dp slot inset) and 48dp touch height.
    Box(
        modifier = modifier
            .padding(end = 5.dp)
            .height(GoatLayout.MinTouchTarget),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .matchParentSize()
                .padding(vertical = 5.dp)
                .goatFloatingSurface(colors = colors, shape = CircleShape),
        )
        Row(
            modifier = Modifier.padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            actions.forEach { item ->
                Box(
                    modifier = Modifier
                        .sizeIn(minWidth = 44.dp, minHeight = GoatLayout.MinTouchTarget)
                        .clip(CircleShape)
                        .semantics(mergeDescendants = true) { contentDescription = item.label }
                        .clickable(enabled = item.enabled, role = Role.Button, onClick = item.onClick),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = item.icon,
                        contentDescription = null,
                        tint = if (item.muted || !item.enabled) colors.iconMuted else colors.icon,
                        modifier = Modifier
                            .size(19.dp)
                            .alpha(if (item.muted || !item.enabled) 0.55f else 1f),
                    )
                }
            }
        }
    }
}

internal data class NewTaskHeaderPillItem(
    val icon: ImageVector,
    val label: String,
    val onClick: () -> Unit,
    val enabled: Boolean = true,
    val muted: Boolean = false,
)

/**
 * RN New Task screen header: floating circular chevron-left back button, left-aligned bold title
 * (and optional subtitle), and optional trailing circular actions or floating action pill.
 */
@Composable
internal fun NewTaskScreenHeader(
    title: String,
    onBack: () -> Unit,
    subtitle: String? = null,
    actions: List<NewTaskHeaderAction> = emptyList(),
    trailing: (@Composable () -> Unit)? = null,
    containerColor: Color = GoatTheme.colors.screen,
    showDivider: Boolean = false,
    allowSidebarToggle: Boolean = false,
    below: (@Composable ColumnScope.() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val leadingKind = rememberAdaptiveDetailLeadingKind(
        allowSidebarToggle = allowSidebarToggle,
        hasBack = true,
    )
    Column(Modifier.fillMaxWidth().background(containerColor).windowInsetsPadding(WindowInsets.statusBars)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.HeaderRowHeight)
                .padding(horizontal = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (leadingKind == AdaptiveDetailLeadingKind.BACK) {
                NewTaskHeaderCircleButton(
                    icon = Icons.AutoMirrored.Rounded.KeyboardArrowLeft,
                    label = stringResource(R.string.action_back),
                    onClick = onBack,
                )
            } else {
                AdaptiveDetailLeadingButton(
                    onBack = onBack,
                    allowSidebarToggle = allowSidebarToggle,
                    backIcon = Icons.AutoMirrored.Rounded.KeyboardArrowLeft,
                )
            }
            Column(Modifier.weight(1f), horizontalAlignment = Alignment.Start) {
                Text(
                    text = title,
                    style = GoatType.HeaderTitle.copy(fontWeight = FontWeight.Bold),
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { heading() },
                )
                if (subtitle != null) {
                    Text(
                        text = subtitle,
                        style = GoatType.Caption,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            if (trailing != null) {
                trailing()
            } else if (actions.isNotEmpty()) {
                Row(horizontalArrangement = Arrangement.End) {
                    actions.forEach { NewTaskHeaderCircleButton(it.icon, it.label, it.onClick) }
                }
            }
        }
        below?.invoke(this)
        if (showDivider) HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
    }
}

/** A rounded grouped card (`cardAlt`: crisp white in Light, raised dark card in Dark) holding rows separated by hairlines. */
@Composable
internal fun NewTaskGroupedCard(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(NewTaskCardRadius))
            .background(GoatTheme.colors.cardAlt),
        content = content,
    )
}

@Composable
internal fun NewTaskRowDivider() {
    HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = GoatTheme.colors.divider)
}

/** RN NavigationRow: leading icon, bold title, one-line subtitle (optionally middle-truncated) and a chevron. */
@Composable
internal fun NewTaskNavigationRow(
    title: String,
    subtitle: String?,
    leading: @Composable () -> Unit,
    onClick: () -> Unit,
    enabled: Boolean = true,
    middleTruncateSubtitle: Boolean = false,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 66.dp)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.size(28.dp), contentAlignment = Alignment.Center) { leading() }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                text = title,
                style = GoatType.RowTitle.copy(fontWeight = FontWeight.Bold),
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (!subtitle.isNullOrEmpty()) {
                if (middleTruncateSubtitle) {
                    MiddleEllipsisText(
                        text = subtitle,
                        style = GoatType.Caption,
                        color = colors.foregroundMuted,
                    )
                } else {
                    Text(
                        text = subtitle,
                        style = GoatType.Caption,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        Icon(
            Icons.AutoMirrored.Rounded.KeyboardArrowRight,
            contentDescription = null,
            tint = colors.foregroundTertiary,
            modifier = Modifier.size(18.dp),
        )
    }
}

/** Single-line text that truncates in the middle (`prefix...suffix`) when wider than its slot. */
@Composable
internal fun MiddleEllipsisText(
    text: String,
    style: TextStyle,
    color: Color,
    modifier: Modifier = Modifier,
) {
    val measurer = rememberTextMeasurer()
    BoxWithConstraints(modifier = modifier.fillMaxWidth()) {
        val maxPx = constraints.maxWidth
        val display = remember(text, style, maxPx, measurer) {
            if (maxPx <= 0 || measurer.measure(text, style, maxLines = 1).size.width <= maxPx) {
                text
            } else {
                ellipsizeMiddleToWidth(text, maxPx) { candidate ->
                    measurer.measure(candidate, style, maxLines = 1).size.width
                }
            }
        }
        Text(
            text = display,
            style = style,
            color = color,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.semantics { contentDescription = text },
        )
    }
}

/** Pure helper for middle-truncation (`...`) under an arbitrary width measurement function. */
internal fun ellipsizeMiddleToWidth(
    text: String,
    maxWidthPx: Int,
    measureWidthPx: (String) -> Int,
): String {
    if (text.length <= 4 || measureWidthPx(text) <= maxWidthPx) return text
    val ellipsis = "..."
    if (measureWidthPx(ellipsis) >= maxWidthPx) return ellipsis
    var low = 2
    var high = text.length - 1
    var best = ellipsis
    while (low <= high) {
        val mid = (low + high) / 2
        val headLen = (mid + 1) / 2
        val tailLen = mid - headLen
        val candidate = text.substring(0, headLen) + ellipsis + text.substring(text.length - tailLen)
        if (measureWidthPx(candidate) <= maxWidthPx) {
            best = candidate
            low = mid + 1
        } else {
            high = mid - 1
        }
    }
    return best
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
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        leading?.invoke()
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(
                text = title,
                style = GoatType.RowTitle.copy(fontWeight = FontWeight.SemiBold),
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (!subtitle.isNullOrEmpty()) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    subtitleLeading?.invoke()
                    Text(
                        text = subtitle,
                        style = GoatType.Caption,
                        color = colors.foregroundMuted,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        if (selected) Icon(Icons.Rounded.Check, contentDescription = stringResource(R.string.w11f_remote_selected), tint = colors.foreground, modifier = Modifier.size(18.dp))
        trailing?.invoke()
    }
}

/** RN ComposerInlineControl: a quiet text control with an icon (or custom leading) and an optional chevron. */
@Composable
internal fun NewTaskInlineControl(
    label: String,
    accessibilityLabel: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    leading: (@Composable (Color) -> Unit)? = null,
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
            .padding(horizontal = 10.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        when {
            leading != null -> leading(tint)
            icon != null -> Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(15.dp))
        }
        Text(label, style = MaterialTheme.typography.bodyMedium, color = tint, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
        if (showChevron) Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = tint, modifier = Modifier.size(14.dp))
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
    /** The message is only a name, such as a project's, and is shown as it is. */
    val messageIsName: Boolean = false,
)

@Composable
internal fun NewTaskAlertDialog(alert: NewTaskAlert, onDismiss: () -> Unit) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = { onDismiss(); alert.onDismiss?.invoke() },
        containerColor = colors.card,
        title = { Text(tr(alert.title), color = colors.foreground) },
        text = alert.message?.let { message -> { Text(if (alert.messageIsName) message else tr.message(message), color = colors.foregroundMuted) } },
        confirmButton = {
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                val okLabel = stringResource(R.string.a8_composer_ok)
                alert.buttons.forEach { button ->
                    val resolvedLabel = if (button.label == "OK") okLabel else tr(button.label)
                    TextButton(onClick = { onDismiss(); button.onClick() }) { Text(resolvedLabel, color = colors.foreground) }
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
    val tr = appCopy()
    val colors = GoatTheme.colors
    var value by rememberSaveable { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        title = { Text(tr(title), color = colors.foreground) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(tr.message(message), color = colors.foregroundMuted)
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
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.bot_roster_cancel), color = colors.foreground) } },
        confirmButton = { TextButton(onClick = { onDismiss(); onConfirm(value) }) { Text(confirmLabel, color = colors.foreground) } },
    )
}
