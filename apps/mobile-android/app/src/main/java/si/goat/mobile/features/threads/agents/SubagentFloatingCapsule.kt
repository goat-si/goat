package si.goat.mobile.features.threads.agents

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Group
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ripple
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * One floating capsule: flat counter segment and flat Stop text.
 * apps/mobile/src/features/threads/floating-working-control.tsx:267-376,510-512,691-718. No inner pills and no dividers.
 * Force stop confirms first (ThreadDetailScreen.tsx:839-847).
 */
@Composable
fun SubagentFloatingCapsule(
    pill: SubagentPillSegment?,
    statusLabel: String?,
    stopAction: CapsuleStopAction?,
    onOpenAgents: () -> Unit,
    onStop: (CapsuleStopAction) -> Unit,
    modifier: Modifier = Modifier,
) {
    if (pill == null && statusLabel == null && stopAction == null) return
    val colors = GoatTheme.colors
    val touchRipple = ripple()
    val agentsInteraction = remember { MutableInteractionSource() }
    val stopInteraction = remember { MutableInteractionSource() }
    Surface(
        modifier = modifier,
        shape = RoundedCornerShape(50),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (statusLabel != null) {
                Text(
                    text = statusLabel,
                    modifier = Modifier.weight(1f, fill = false).padding(horizontal = 16.dp),
                    color = colors.foreground,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    style = GoatTokens.TabularNumericStyle,
                )
            }
            if (pill != null) {
                Row(
                    modifier = Modifier
                        .heightIn(min = 48.dp)
                        .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                        .clickable(
                            interactionSource = agentsInteraction,
                            indication = touchRipple,
                            onClickLabel = "Opens this turn's agents",
                            role = Role.Button,
                            onClick = onOpenAgents,
                        )
                        .semantics { contentDescription = pill.accessibilityLabel }
                        .padding(horizontal = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Group,
                        contentDescription = null,
                        modifier = Modifier.size(16.dp),
                        tint = colors.foregroundMuted,
                    )
                    Text(
                        text = pill.label,
                        modifier = Modifier.padding(start = 6.dp),
                        color = colors.foreground,
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Medium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        style = GoatTokens.TabularNumericStyle,
                    )
                }
            }
            if (stopAction != null) {
                val enabled = stopAction.enabled
                // Min size lives on the box. Text alone top-aligns inside a 48dp target.
                Box(
                    modifier = Modifier
                        .heightIn(min = 48.dp)
                        .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                        .alpha(if (enabled) 1f else 0.5f)
                        .clickable(
                            interactionSource = stopInteraction,
                            indication = touchRipple,
                            enabled = enabled,
                            role = Role.Button,
                            onClick = { onStop(stopAction) },
                        )
                        .semantics {
                            role = Role.Button
                            contentDescription = stopAction.accessibilityLabel
                        }
                        .padding(horizontal = 16.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = stopAction.label,
                        color = colors.foreground,
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Medium,
                        maxLines = 1,
                    )
                }
            }
        }
    }
}

/** apps/mobile/src/features/threads/ThreadDetailScreen.tsx:608-622,837-848. */
@Composable
fun SubagentFloatingCapsule(
    viewModel: AgentAwarenessViewModel,
    onOpenAgents: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    SubagentFloatingCapsule(
        state.pill, state.statusLabel, state.stopAction, onOpenAgents,
        onStop = { action ->
            when (action.kind) {
                CapsuleStopKind.FORCE_STOP -> viewModel.requestForceStop(action.runId)
                CapsuleStopKind.BACKGROUND_STOP -> viewModel.stopBackgroundWork()
            }
        },
        modifier = modifier,
    )
    state.stopAlert?.let { AgentAlertDialog(it, viewModel::dismissStopMessage) }
    state.pendingForceStopId?.let { runId ->
        AlertDialog(
            onDismissRequest = viewModel::cancelForceStop,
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
            confirmButton = {
                TextButton(
                    onClick = { viewModel.confirmForceStop(runId) },
                    modifier = Modifier.heightIn(min = 48.dp),
                ) {
                    Text(text = "Force stop", color = colors.danger, fontSize = 14.sp)
                }
            },
            dismissButton = {
                TextButton(
                    onClick = viewModel::cancelForceStop,
                    modifier = Modifier.heightIn(min = 48.dp),
                ) {
                    Text(text = "Cancel", color = colors.foreground, fontSize = 14.sp)
                }
            },
        )
    }
}
