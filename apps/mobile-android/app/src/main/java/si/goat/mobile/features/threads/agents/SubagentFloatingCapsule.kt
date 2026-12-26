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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.l10n.capsuleStatusCopy
import si.goat.mobile.designsystem.l10n.capsuleStopCopy
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * One floating capsule: flat counter segment and flat Stop text.
 * apps/mobile/src/features/threads/floating-working-control.tsx:267-376,510-512,691-718. No inner pills and no dividers.
 * Force stop confirms first (ThreadDetailScreen.tsx:839-847).
 * [CapsuleStopPolicy] keeps canonical English; the phone's language is applied here ([capsuleStatusCopy]).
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
    val copy = capsuleStatusCopy()
    val openAgentsLabel = stringResource(R.string.l10n_capsule_open_agents)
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
                    text = copy(statusLabel),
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
                val pillDescription = copy(pill.accessibilityLabel)
                Row(
                    modifier = Modifier
                        .heightIn(min = 48.dp)
                        .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                        .clickable(
                            interactionSource = agentsInteraction,
                            indication = touchRipple,
                            onClickLabel = openAgentsLabel,
                            role = Role.Button,
                            onClick = onOpenAgents,
                        )
                        .semantics { contentDescription = pillDescription }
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
                        text = copy(pill.label),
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
                val stopDescription = copy(stopAction.accessibilityLabel)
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
                            contentDescription = stopDescription
                        }
                        .padding(horizontal = 16.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = copy(stopAction.label),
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
    val stopCopy = capsuleStopCopy()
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
    state.stopAlert?.let { alert ->
        AgentAlertDialog(alert.copy(title = stopCopy(alert.title), message = alert.message?.let { localizedStopMessage(stopCopy, it) }), viewModel::dismissStopMessage)
    }
    state.pendingForceStopId?.let { runId ->
        AlertDialog(
            onDismissRequest = viewModel::cancelForceStop,
            title = {
                Text(
                    text = stringResource(R.string.l10n_capsule_force_stop_title),
                    color = colors.foreground,
                    fontSize = 16.sp,
                )
            },
            text = {
                Text(
                    text = stringResource(R.string.l10n_capsule_force_stop_message),
                    color = colors.foregroundMuted,
                    fontSize = 14.sp,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = { viewModel.confirmForceStop(runId) },
                    modifier = Modifier.heightIn(min = 48.dp),
                ) {
                    Text(text = stringResource(R.string.l10n_capsule_force_stop), color = colors.danger, fontSize = 14.sp)
                }
            },
            dismissButton = {
                TextButton(
                    onClick = viewModel::cancelForceStop,
                    modifier = Modifier.heightIn(min = 48.dp),
                ) {
                    Text(text = stringResource(R.string.action_cancel), color = colors.foreground, fontSize = 14.sp)
                }
            },
        )
    }
}

/**
 * The message of a failed Stop in the phone's language. Only the sentences [CapsuleStopPolicy.stopFailureSummary] writes
 * itself are translated; a single failure is the computer's own reason and stays exactly as it came.
 */
internal fun localizedStopMessage(copy: (String) -> String, message: String): String =
    if (message == STOP_TRY_AGAIN || message.startsWith(STOP_SUMMARY_PARTIAL) || message.startsWith(STOP_SUMMARY_NONE)) copy(message) else message

private const val STOP_TRY_AGAIN = "Try again."
private const val STOP_SUMMARY_PARTIAL = "Stopped "
private const val STOP_SUMMARY_NONE = "Could not stop "
