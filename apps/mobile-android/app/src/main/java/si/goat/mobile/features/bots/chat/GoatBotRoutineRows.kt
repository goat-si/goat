package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Link
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

@Composable
internal fun GoatBotRoutineBlock(
    routine: GoatBotRoutine,
    nowMillis: Long,
    toggling: Boolean,
    running: Boolean,
    access: BotRoutineContext?,
    editing: Boolean,
    onEdit: (() -> Unit)?,
    onDelete: () -> Unit,
    onToggle: (Boolean) -> Unit,
    onRun: () -> Unit,
) {
    val colors = GoatTheme.colors
    var expanded by remember(routine.id) { mutableStateOf(false) }
    val busy = toggling || running || editing
    val operate = !busy && access?.canOperate != false
    val webhook = routine.schedule is GoatBotRoutineSchedule.Webhook
    val outcome = GoatBotRoutineFormat.resolveOutcome(routine)
    val nextLabel = localizedRoutineNextText(routine, nowMillis)
    val lastLabel = localizedRoutineLastText(routine, outcome, nowMillis)

    val outcomeIcon = when (outcome) {
        GoatBotRoutineRunOutcome.COMPLETED -> Icons.Outlined.CheckCircle
        GoatBotRoutineRunOutcome.UNCONFIRMED -> Icons.Outlined.WarningAmber
        GoatBotRoutineRunOutcome.FAILED -> Icons.Outlined.ErrorOutline
        GoatBotRoutineRunOutcome.RUNNING,
        GoatBotRoutineRunOutcome.NEVER,
        -> Icons.Outlined.Schedule
    }
    val outcomeTint = when (outcome) {
        GoatBotRoutineRunOutcome.COMPLETED -> colors.statusOnline
        GoatBotRoutineRunOutcome.UNCONFIRMED -> colors.warning
        GoatBotRoutineRunOutcome.FAILED -> colors.danger
        GoatBotRoutineRunOutcome.RUNNING -> colors.focus
        GoatBotRoutineRunOutcome.NEVER -> colors.foregroundMuted
    }
    val outcomeTextColor = when (outcome) {
        GoatBotRoutineRunOutcome.UNCONFIRMED -> colors.warning
        GoatBotRoutineRunOutcome.FAILED -> colors.danger
        else -> colors.foregroundMuted
    }
    val outcomeTag = when (outcome) {
        GoatBotRoutineRunOutcome.UNCONFIRMED -> "routine-outcome-unconfirmed-${routine.id}"
        GoatBotRoutineRunOutcome.FAILED -> "routine-outcome-failed-${routine.id}"
        GoatBotRoutineRunOutcome.COMPLETED -> "routine-outcome-completed-${routine.id}"
        GoatBotRoutineRunOutcome.RUNNING -> "routine-outcome-running-${routine.id}"
        GoatBotRoutineRunOutcome.NEVER -> "routine-outcome-never-${routine.id}"
    }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(
                modifier = Modifier
                    .weight(1f)
                    .clickable(onClickLabel = if (expanded) "Hide prompt" else "Show prompt") { expanded = !expanded }
                    .padding(end = 12.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(
                    text = routine.title,
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    Icon(
                        imageVector = if (webhook) Icons.Outlined.Link else Icons.Outlined.Schedule,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(14.dp),
                    )
                    Text(
                        text = "${GoatBotRoutineFormat.scheduleText(routine.schedule)} · $nextLabel",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                Row(
                    modifier = Modifier.testTag(outcomeTag),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    Icon(
                        imageVector = outcomeIcon,
                        contentDescription = null,
                        tint = outcomeTint,
                        modifier = Modifier.size(14.dp),
                    )
                    Text(
                        text = lastLabel,
                        style = MaterialTheme.typography.bodySmall,
                        color = outcomeTextColor,
                    )
                }
                if (webhook) {
                    Text(
                        text = if (routine.enabled && routine.workTrigger) {
                            "Signed deliveries to the webhook URL start work in its project."
                        } else {
                            GoatBotRoutineFormat.webhookDetail(routine.enabled)
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            }
            Switch(
                checked = routine.enabled,
                onCheckedChange = onToggle,
                enabled = operate && (!routine.workTrigger || access?.canManage == true),
                modifier = Modifier.semantics {
                    contentDescription = GoatBotRoutineFormat.switchLabel(routine.enabled, routine.title)
                },
                colors = SwitchDefaults.colors(
                    checkedTrackColor = colors.switchActiveTrack,
                    checkedThumbColor = colors.switchActiveThumb,
                    uncheckedTrackColor = colors.switchInactiveTrack,
                    uncheckedThumbColor = colors.switchInactiveThumb,
                    uncheckedBorderColor = colors.border,
                ),
            )
        }

        if (routine.recentRuns.isNotEmpty()) {
            GoatBotRoutineRecentRunsStrip(
                routineId = routine.id,
                runs = routine.recentRuns,
                nowMillis = nowMillis,
            )
        }

        if (expanded && routine.prompt.isNotBlank()) {
            Text(
                text = routine.prompt,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }
        if (webhook && routine.workTrigger) {
            Text(
                text = if (access?.canManage == true) {
                    stringResource(R.string.goat_bot_routine_rotate_from_edit)
                } else {
                    "Manage the URL and signing secret on web or desktop."
                },
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }

        val showCrud = access?.showCrud == true
        if (!webhook || showCrud) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (!webhook) {
                    val runNowLabel = stringResource(R.string.fleet_run_now)
                    TextButton(
                        onClick = onRun,
                        enabled = operate,
                        modifier = Modifier
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .semantics { contentDescription = "$runNowLabel ${routine.title}" },
                        colors = ButtonDefaults.textButtonColors(
                            contentColor = colors.foreground,
                            disabledContentColor = colors.foregroundMuted,
                        ),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.PlayArrow,
                            contentDescription = null,
                            modifier = Modifier.size(16.dp),
                        )
                        Spacer(modifier = Modifier.size(4.dp))
                        Text(runNowLabel, style = MaterialTheme.typography.labelLarge)
                    }
                }
                if (showCrud && onEdit != null) {
                    TextButton(
                        enabled = !busy && access!!.canManage,
                        onClick = onEdit,
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                        colors = ButtonDefaults.textButtonColors(
                            contentColor = colors.foregroundMuted,
                            disabledContentColor = colors.foregroundTertiary,
                        ),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Edit,
                            contentDescription = null,
                            modifier = Modifier.size(15.dp),
                        )
                        Spacer(modifier = Modifier.size(4.dp))
                        Text(stringResource(R.string.action_edit), style = MaterialTheme.typography.labelLarge)
                    }
                }
                Spacer(modifier = Modifier.weight(1f))
                if (showCrud) {
                    TextButton(
                        enabled = !busy && access!!.canManage,
                        onClick = onDelete,
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                        colors = ButtonDefaults.textButtonColors(
                            contentColor = colors.danger.copy(alpha = 0.85f),
                            disabledContentColor = colors.foregroundTertiary,
                        ),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.DeleteOutline,
                            contentDescription = null,
                            modifier = Modifier.size(15.dp),
                        )
                        Spacer(modifier = Modifier.size(4.dp))
                        Text(stringResource(R.string.library_rn_da49b8271b9dffa0), style = MaterialTheme.typography.labelMedium)
                    }
                }
            }
        }
    }
}

@Composable
private fun localizedRoutineNextText(routine: GoatBotRoutine, nowMillis: Long): String {
    if (!routine.enabled) return stringResource(R.string.bot_routine_next_paused)
    if (routine.schedule is GoatBotRoutineSchedule.Webhook) return stringResource(R.string.bot_routine_next_listening)
    val next = routine.nextRunAtMillis ?: return stringResource(R.string.bot_routine_next_unscheduled)
    val diff = next - nowMillis
    return if (diff <= 60_000L) {
        stringResource(R.string.bot_routine_next_due_soon)
    } else {
        GoatBotRoutineFormat.nextText(routine, nowMillis)
    }
}

@Composable
private fun localizedRoutineLastText(
    routine: GoatBotRoutine,
    outcome: GoatBotRoutineRunOutcome,
    nowMillis: Long,
): String {
    if (outcome == GoatBotRoutineRunOutcome.NEVER) return stringResource(R.string.bot_routine_status_never)
    val prefix = stringResource(R.string.bot_routine_last_run_prefix)
    val ago = routine.lastRunAtMillis?.let { " ${GoatBotRoutineFormat.agoTextPublic(it, nowMillis)}" }.orEmpty()
    val statusWord = localizedRoutineOutcomeLabel(outcome)
    val error = routine.lastError?.lineSequence()?.firstOrNull()?.trim().orEmpty()
    return "$prefix$ago · $statusWord" + if (error.isEmpty()) "" else ": $error"
}
