package si.goat.mobile.features.agentawareness

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CallSplit
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.outlined.CloseFullscreen
import androidx.compose.material.icons.outlined.HourglassEmpty
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.outlined.TrackChanges
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material.icons.outlined.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Flat segments and confirmation dialogs inside [SubagentFloatingCapsule].
 * RN truth:
 * - apps/mobile/src/features/threads/floating-working-control.tsx:401-637,691-720
 * - apps/mobile/src/features/devices/device-preview-button.tsx:6-43
 * - apps/mobile/src/features/browser/browser-preview-button.tsx:6-38
 */
@Composable
internal fun FloatingStatusSegment(
    status: FloatingWorkingStatus,
    nowMs: Long,
    plainLabelOnly: Boolean,
    onOpenBackgroundWork: (() -> Unit)?,
    onOpenChildInput: ((String) -> Unit)?,
    onOpenExtensionStatus: ((ExtensionStatusSummary) -> Unit)?,
    onPressHeldStatus: ((FloatingWorkingStatus.Held) -> Unit)?,
    onReconnect: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val touchRipple = ripple()
    val interaction = remember(status) { MutableInteractionSource() }

    val clickAction: (() -> Unit)? = when (status) {
        is FloatingWorkingStatus.Background -> onOpenBackgroundWork
        is FloatingWorkingStatus.ChildInput -> onOpenChildInput?.let { cb -> { cb(status.childThreadId) } }
        is FloatingWorkingStatus.Extension -> onOpenExtensionStatus?.let { cb ->
            { cb(ExtensionStatusSummary(status.label, status.fullText)) }
        }
        is FloatingWorkingStatus.Held -> onPressHeldStatus?.let { cb -> { cb(status) } }
        is FloatingWorkingStatus.Connection -> onReconnect
        else -> null
    }
    val displayText = FloatingWorkingStatusProducer.displayLabel(status, nowMs)
    val a11yLabel = when (status) {
        FloatingWorkingStatus.Compacting -> "Compacting"
        is FloatingWorkingStatus.ChildInput -> status.accessibilityLabel
        is FloatingWorkingStatus.Background -> status.accessibilityLabel
        is FloatingWorkingStatus.Goal -> status.accessibilityLabel
        is FloatingWorkingStatus.Held -> status.accessibilityLabel
        else -> displayText
    }

    Row(
        modifier = modifier
            .heightIn(min = 48.dp)
            .then(
                if (clickAction != null) {
                    Modifier.clickable(
                        interactionSource = interaction,
                        indication = touchRipple,
                        role = Role.Button,
                        onClick = clickAction,
                    )
                } else {
                    Modifier
                },
            )
            .semantics {
                contentDescription = a11yLabel
                if (clickAction != null) role = Role.Button
            }
            .padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (!plainLabelOnly) {
            StatusLeadingGlyph(status = status)
        }
        Text(
            text = displayText,
            modifier = Modifier.weight(1f, fill = false),
            color = colors.foreground,
            fontSize = 12.sp,
            fontWeight = FontWeight.Medium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            style = GoatTokens.TabularNumericStyle,
        )
        if (!plainLabelOnly && status is FloatingWorkingStatus.Extension) {
            Icon(
                imageVector = Icons.Outlined.KeyboardArrowDown,
                contentDescription = null,
                modifier = Modifier.size(12.dp),
                tint = colors.foreground,
            )
        }
    }
}

@Composable
private fun StatusLeadingGlyph(status: FloatingWorkingStatus) {
    val colors = GoatTheme.colors
    when (status) {
        is FloatingWorkingStatus.Working,
        is FloatingWorkingStatus.Extension,
        -> Unit
        FloatingWorkingStatus.Compacting -> Icon(
            imageVector = Icons.Outlined.CloseFullscreen,
            contentDescription = null,
            modifier = Modifier.size(14.dp),
            tint = colors.foreground,
        )
        is FloatingWorkingStatus.ChildInput -> Icon(
            imageVector = Icons.Outlined.ChatBubbleOutline,
            contentDescription = null,
            modifier = Modifier.size(14.dp),
            tint = colors.foreground,
        )
        is FloatingWorkingStatus.Background -> Icon(
            imageVector = when (status.icon) {
                BackgroundStatusIcon.HOURGLASS -> Icons.Outlined.HourglassEmpty
                BackgroundStatusIcon.EYE -> Icons.Outlined.Visibility
                BackgroundStatusIcon.TERMINAL -> Icons.Outlined.Terminal
            },
            contentDescription = null,
            modifier = Modifier.size(14.dp),
            tint = colors.foregroundMuted,
        )
        is FloatingWorkingStatus.Stop -> if (status.unresponsive) {
            Icon(
                imageVector = Icons.Outlined.Warning,
                contentDescription = null,
                modifier = Modifier.size(14.dp),
                tint = colors.warning,
            )
        } else {
            CircularProgressIndicator(
                modifier = Modifier.size(13.dp),
                strokeWidth = 1.5.dp,
                color = colors.foregroundMuted,
            )
        }
        is FloatingWorkingStatus.Goal -> Icon(
            imageVector = Icons.Outlined.TrackChanges,
            contentDescription = null,
            modifier = Modifier.size(14.dp),
            tint = colors.foreground,
        )
        is FloatingWorkingStatus.Preparing -> Icon(
            imageVector = Icons.Outlined.CallSplit,
            contentDescription = null,
            modifier = Modifier.size(14.dp),
            tint = colors.foreground,
        )
        is FloatingWorkingStatus.Held -> Icon(
            imageVector = Icons.Outlined.Schedule,
            contentDescription = null,
            modifier = Modifier.size(14.dp),
            tint = colors.foreground,
        )
        is FloatingWorkingStatus.Connection -> Box(
            modifier = Modifier
                .size(8.dp)
                .background(colors.danger, CircleShape),
        )
    }
}

@Composable
internal fun PreviewSegmentButton(
    icon: ImageVector,
    count: Int,
    compact: Boolean,
    accessibilityLabel: String,
    clickLabel: String,
    expandedText: String,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val interaction = remember { MutableInteractionSource() }
    Box(
        modifier = Modifier
            .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
            .clickable(
                interactionSource = interaction,
                indication = ripple(),
                onClickLabel = clickLabel,
                role = Role.Button,
                onClick = onClick,
            )
            .semantics { contentDescription = accessibilityLabel }
            .padding(horizontal = if (compact) 12.dp else 14.dp),
        contentAlignment = Alignment.Center,
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                modifier = Modifier.size(18.dp),
                tint = colors.foreground,
            )
            if (!compact) {
                Text(
                    text = expandedText,
                    color = colors.foreground,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                )
            } else if (count > 1) {
                Box(
                    modifier = Modifier
                        .sizeIn(minWidth = 18.dp, minHeight = 18.dp)
                        .background(colors.primary, CircleShape)
                        .padding(horizontal = 4.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = count.toString(),
                        color = colors.onPrimary,
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Bold,
                        style = GoatTokens.TabularNumericStyle,
                    )
                }
            }
        }
    }
}

/** apps/mobile/src/features/threads/floating-working-control.tsx:691-720. Red ink only while pressed. */
@Composable
internal fun CapsuleStopSegment(action: CapsuleStopAction, onStop: () -> Unit) {
    val colors = GoatTheme.colors
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val active = pressed && action.enabled
    Box(
        modifier = Modifier
            .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
            .alpha(if (action.enabled) 1f else 0.5f)
            .clickable(
                interactionSource = interaction,
                indication = ripple(),
                enabled = action.enabled,
                role = Role.Button,
                onClick = onStop,
            )
            .semantics {
                role = Role.Button
                contentDescription = action.accessibilityLabel
            }
            .padding(start = 12.dp, end = 16.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = action.label,
            color = if (active) colors.danger else colors.foreground,
            fontSize = 12.sp,
            fontWeight = FontWeight.Medium,
            maxLines = 1,
        )
    }
}

@Composable
internal fun ForceStopConfirmDialog(
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        title = {
            Text(
                text = CapsuleStopPolicy.FORCE_STOP_CONFIRM_TITLE,
                color = colors.foreground,
                fontSize = 16.sp,
            )
        },
        text = {
            Text(
                text = CapsuleStopPolicy.FORCE_STOP_CONFIRM_MESSAGE,
                color = colors.foregroundMuted,
                fontSize = 14.sp,
            )
        },
        containerColor = colors.card,
        confirmButton = {
            TextButton(onClick = onConfirm, modifier = Modifier.heightIn(min = 48.dp)) {
                Text(text = "Force stop", color = colors.danger, fontSize = 14.sp)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, modifier = Modifier.heightIn(min = 48.dp)) {
                Text(text = "Cancel", color = colors.foreground, fontSize = 14.sp)
            }
        },
    )
}

@Composable
internal fun HeldTurnStopConfirmDialog(
    held: FloatingWorkingStatus.Held,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(text = held.label, color = colors.foreground, fontSize = 16.sp) },
        text = {
            Text(
                text = "${held.description} ${FloatingWorkingStatusProducer.HELD_TURN_STOP_NOTE}",
                color = colors.foregroundMuted,
                fontSize = 14.sp,
            )
        },
        containerColor = colors.card,
        confirmButton = {
            TextButton(onClick = onConfirm, modifier = Modifier.heightIn(min = 48.dp)) {
                Text(text = "Stop that turn", color = colors.danger, fontSize = 14.sp)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, modifier = Modifier.heightIn(min = 48.dp)) {
                Text(text = "Keep waiting", color = colors.foreground, fontSize = 14.sp)
            }
        },
    )
}
